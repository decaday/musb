use super::*;
use crate::alloc_endpoint::{self, EndpointConfig, EndpointData};
use crate::info::ENDPOINTS;

/// MUSB driver.
pub struct MusbDriver<'d, T: MusbInstance> {
    phantom: PhantomData<&'d mut T>,
    alloc: [EndpointData; ENDPOINTS.len()],
    #[cfg(not(musb_fixed_fifo))]
    next_fifo_addr_8bytes: u16,
}

impl<'d, T: MusbInstance> MusbDriver<'d, T> {
    /// Create a new USB driver.
    pub fn new() -> Self {
        #[cfg(not(musb_fixed_fifo))]
        let next_fifo_addr_8bytes = 8; // Start after EP0's 64 bytes

        let regs = T::regs();
        regs.index().write(|w| w.set_index(0));

        // Initialize the bus so that it signals that power is available
        BUS_WAKER.wake();

        Self {
            phantom: PhantomData,
            alloc: [EndpointData {
                ep_conf: EndpointConfig {
                    ep_type: EndpointType::Bulk,
                    tx_max_packet_size: 0,
                    rx_max_packet_size: 0,
                    #[cfg(not(musb_fixed_fifo))]
                    tx_fifo_size_bits: 0,
                    #[cfg(not(musb_fixed_fifo))]
                    rx_fifo_size_bits: 0,
                    #[cfg(not(musb_fixed_fifo))]
                    tx_fifo_addr_8bytes: 0,
                    #[cfg(not(musb_fixed_fifo))]
                    rx_fifo_addr_8bytes: 0,
                },
                used_tx: false,
                used_rx: false,
            }; ENDPOINTS.len()],
            #[cfg(not(musb_fixed_fifo))]
            next_fifo_addr_8bytes,
        }
    }

    pub fn alloc_endpoint<D: Dir>(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Endpoint<'d, T, D>, driver::EndpointAllocError> {
        let interval = match ep_type {
            EndpointType::Bulk | EndpointType::Control => EndpointInterval::NONE,
            _ => EndpointInterval::from_ms(interval_ms),
        };
        self.alloc_config(&driver::EndpointConfig::new(
            ep_addr,
            ep_type,
            max_packet_size,
            interval,
        ))
    }

    fn alloc_config<D: Dir>(
        &mut self,
        config: &driver::EndpointConfig,
    ) -> Result<Endpoint<'d, T, D>, driver::EndpointAllocError> {
        if !(1..=1023).contains(&config.max_packet_size)
            || config.ep_type == EndpointType::Control
            || config
                .addr
                .is_some_and(|addr| addr.index() == 0 || addr.direction() != D::dir())
        {
            return Err(driver::EndpointAllocError);
        }

        let index = alloc_endpoint::alloc_endpoint(
            &mut self.alloc,
            #[cfg(not(musb_fixed_fifo))]
            &mut self.next_fifo_addr_8bytes,
            config.ep_type,
            config.addr.map(|addr| addr.index() as u8),
            D::dir(),
            config.max_packet_size,
        )
        .map_err(|_| driver::EndpointAllocError)?;

        Ok(Endpoint {
            _phantom: PhantomData,
            info: EndpointInfo::new(
                EndpointAddress::from_parts(index as usize, D::dir()),
                config.ep_type,
                config.max_packet_size,
                config.interval,
            ),
        })
    }

    pub fn start(self, control_max_packet_size: u16) -> Bus<'d, T> {
        core::assert!(matches!(control_max_packet_size, 8 | 16 | 32 | 64));
        EP_TX_ENABLED.store(0, Ordering::Release);
        EP_RX_ENABLED.store(0, Ordering::Release);
        Bus {
            phantom: self.phantom,
            ep_confs: self.alloc.map(|endpoint| endpoint.ep_conf),
            inited: false,
            enabled: false,
            control: ControlPipe::new(control_max_packet_size),
        }
    }
}

impl<'d, T: MusbInstance> driver::Driver<'d> for MusbDriver<'d, T> {
    type EndpointOut = Endpoint<'d, T, Out>;
    type EndpointIn = Endpoint<'d, T, In>;
    type Bus = Bus<'d, T>;

    fn max_speed(&self) -> Speed {
        Speed::Full
    }

    fn alloc_endpoint_in(
        &mut self,
        config: &driver::EndpointConfig,
    ) -> Result<Self::EndpointIn, driver::EndpointAllocError> {
        self.alloc_config(config)
    }

    fn alloc_endpoint_out(
        &mut self,
        config: &driver::EndpointConfig,
    ) -> Result<Self::EndpointOut, driver::EndpointAllocError> {
        self.alloc_config(config)
    }

    fn start(self, control_max_packet_size: u16) -> Self::Bus {
        self.start(control_max_packet_size)
    }
}
