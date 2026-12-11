use super::*;

use crate::alloc_endpoint::EndpointConfig;
use crate::common_impl;
use crate::info::ENDPOINTS;

/// USB bus.
pub struct Bus<'d, T: MusbInstance> {
    pub(super) phantom: PhantomData<&'d mut T>,
    pub(super) ep_confs: [EndpointConfig; ENDPOINTS.len()],
    pub(super) inited: bool,
    pub(super) enabled: bool,
    pub(super) control: ControlPipe,
}

impl<'d, T: MusbInstance> Bus<'d, T> {
    fn init(&self) {
        #[cfg(not(musb_lite))]
        trace!("musb/bus init: DEVCTL: {:b}", T::regs().devctl().read().0);
        common_impl::bus_init::<T>();
    }

    fn disable_endpoints(&self) {
        EP_TX_ENABLED.store(0, Ordering::Release);
        EP_RX_ENABLED.store(0, Ordering::Release);
        for waker in EP_TX_WAKERS.iter().chain(&EP_RX_WAKERS) {
            waker.wake();
        }
    }
}

impl<'d, T: MusbInstance> driver::Bus for Bus<'d, T> {
    async fn poll(&mut self) -> Event {
        poll_fn(move |cx| {
            BUS_WAKER.register(cx.waker());

            let regs = T::regs();

            // TODO: implement VBUS detection.
            if !self.inited {
                self.init();
                self.inited = true;
                return Poll::Ready(Event::PowerDetected);
            }

            if IRQ_RESET.load(Ordering::Acquire) {
                IRQ_RESET.store(false, Ordering::Relaxed);
                self.control.reset();

                // Hardware reset clears EP0. A SETUP in its FIFO now belongs to the new session.
                for index in 1..ENDPOINTS.len() {
                    regs.index().write(|w| w.set_index(index as _));
                    regs.txcsrl().modify(|w| w.set_flush_fifo(true));
                    regs.txcsrl().modify(|w| w.set_flush_fifo(true));
                }

                trace!("musb/poll: reset");

                // A reset unconfigures the device: endpoints stay disabled until
                // the host sets a configuration again.
                self.disable_endpoints();

                return Poll::Ready(Event::Reset(Speed::Full));
            }

            if IRQ_SUSPEND.load(Ordering::Acquire) {
                IRQ_SUSPEND.store(false, Ordering::Relaxed);
                return Poll::Ready(Event::Suspend);
            }
            if IRQ_RESUME.load(Ordering::Acquire) {
                IRQ_RESUME.store(false, Ordering::Relaxed);
                return Poll::Ready(Event::Resume);
            }
            if self.enabled {
                if let Some(setup) = self.control.take_setup::<T>() {
                    return Poll::Ready(Event::Setup(setup));
                }
            }

            Poll::Pending
        })
        .await
    }

    fn control_max_packet_size(&self) -> usize {
        self.control.max_packet_size
    }

    async fn control_data_out(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        self.control.data_out::<T>(buf).await
    }

    async fn control_data_in(
        &mut self,
        data: &[u8],
        needs_zlp: bool,
    ) -> Result<(), EndpointDisabledError> {
        self.control.data_in::<T>(data, needs_zlp).await
    }

    async fn control_accept(&mut self) {
        self.control.accept::<T>();
    }

    async fn control_reject(&mut self) {
        self.control.reject::<T>();
    }

    async fn control_accept_set_address(&mut self, addr: u8) {
        self.control.accept_set_address::<T>(addr).await;
    }

    async fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        if self.has_halt(ep_addr) {
            endpoint::set_stalled::<T>(ep_addr, stalled);
        }
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        self.has_halt(ep_addr) && endpoint::is_stalled::<T>(ep_addr)
    }

    fn endpoint_is_enabled(&mut self, ep_addr: EndpointAddress) -> bool {
        if ep_addr.index() == 0 {
            return self.enabled;
        }
        endpoint::is_enabled(ep_addr)
    }

    async fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        trace!("musb/bus/set_enabled: {:x} {}", u8::from(ep_addr), enabled);
        let ep_index = ep_addr.index();
        let Some(config) = self.ep_confs.get(ep_index) else {
            return;
        };
        if ep_index == 0
            || match ep_addr.direction() {
                Direction::In => config.tx_max_packet_size == 0,
                Direction::Out => config.rx_max_packet_size == 0,
            }
        {
            return;
        }

        if enabled {
            match ep_addr.direction() {
                Direction::Out => common_impl::ep_rx_enable::<T>(ep_index as u8, config),
                Direction::In => common_impl::ep_tx_enable::<T>(ep_index as u8, config),
            }
        }
        endpoint::set_enabled(ep_addr, enabled);
    }

    async fn enable(&mut self) {
        self.enabled = true;
        T::regs().faddr().write(|w| w.set_func_addr(0));

        #[cfg(not(musb_lite))]
        T::regs().power().modify(|w| {
            w.set_hs_enab(false);
            w.set_soft_conn(true);
        });
    }
    async fn disable(&mut self) {
        #[cfg(not(musb_lite))]
        T::regs().power().modify(|w| {
            w.set_soft_conn(false);
        });
        self.enabled = false;
        self.inited = false;
        self.control.reset();
        self.disable_endpoints();
    }

    /// Drive resume signalling for 10 ms, inside the 1-15 ms USB 2.0 allows
    /// (§7.1.7.7); the host takes over from there. The core raises no Resume
    /// interrupt for a resume it started, so the bus is resumed on return.
    #[cfg(feature = "embassy-time")]
    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        T::regs().power().modify(|w| w.set_resume(true));
        embassy_time::Timer::after_millis(10).await;
        T::regs().power().modify(|w| w.set_resume(false));
        Ok(())
    }

    #[cfg(not(feature = "embassy-time"))]
    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        Err(Unsupported)
    }
}

impl<T: MusbInstance> Bus<'_, T> {
    fn has_halt(&self, addr: EndpointAddress) -> bool {
        let Some(config) = self.ep_confs.get(addr.index()) else {
            return false;
        };
        let allocated = match addr.direction() {
            Direction::In => config.tx_max_packet_size != 0,
            Direction::Out => config.rx_max_packet_size != 0,
        };
        allocated && matches!(config.ep_type, EndpointType::Bulk | EndpointType::Interrupt)
    }
}
