/// `usb-device` implementation.
// Although MUSB's control transfer has a state machine, there are no
// corresponding registers. This makes it impossible to determine if
// a packet is a Setup packet without knowing the state.
//
// The state of the `usb-device`'s control transfer state machine
// cannot be accessed at the porting layer, so we need to manually
// determine whether to set the data_end bit.
//
// `usb-device` sends a zero-length packet after receiving data in
// control transfer, while MUSB doesn't need this behavior, we still
// need to tell `usb-device` that this packet was sent successfully.
// (see ControlStateEnum::Accepted)

// Therefore, this porting layer maintains its own state machine:
// `UsbdBus.control_state`.
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use embassy_usb_driver::{Direction, EndpointType};
use usb_device::bus::PollResult;
use usb_device::{UsbDirection, UsbError};

use crate::alloc_endpoint::{self, EndpointAllocError, EndpointConfig, EndpointData};
use crate::common_impl::{self, with_indexed_ep};
use crate::{trace, warn};
use crate::MusbInstance;
use crate::info::ENDPOINTS;

mod control_state;
use control_state::{ControlState, ControlStateEnum};

#[cfg(all(not(musb_fixed_fifo), feature = "usb-device-impl"))]
compile_error!("`usb-device` driver does not currently support dynamic FIFO size.");

pub struct UsbdBus<T: MusbInstance> {
    phantom: PhantomData<T>,
    endpoints: [EndpointData; ENDPOINTS.len()],
    control_state: ControlState,
}

impl<T: MusbInstance> UsbdBus<T> {
    pub fn new() -> Self {
        Self {
            phantom: PhantomData,
            endpoints: [EndpointData {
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
            control_state: ControlState::new(),
        }
    }
}

impl<T: MusbInstance> usb_device::bus::UsbBus for UsbdBus<T> {
    fn alloc_ep(
        &mut self,
        ep_dir: usb_device::UsbDirection,
        ep_addr: Option<usb_device::endpoint::EndpointAddress>,
        ep_type: usb_device::endpoint::EndpointType,
        max_packet_size: u16,
        _interval: u8,
    ) -> usb_device::Result<usb_device::endpoint::EndpointAddress> {
        if ep_addr.is_some_and(|addr| addr.direction() != ep_dir) {
            return Err(UsbError::InvalidEndpoint);
        }
        let index = ep_addr.map(|addr| addr.index() as u8);
        let ep_type = match ep_type {
            usb_device::endpoint::EndpointType::Bulk => EndpointType::Bulk,
            usb_device::endpoint::EndpointType::Interrupt => EndpointType::Interrupt,
            usb_device::endpoint::EndpointType::Isochronous { .. } => EndpointType::Isochronous,
            usb_device::endpoint::EndpointType::Control => EndpointType::Control,
        };
        let dir = match ep_dir {
            usb_device::UsbDirection::In => Direction::In,
            usb_device::UsbDirection::Out => Direction::Out,
        };

        alloc_endpoint::alloc_endpoint(&mut self.endpoints, ep_type, index, dir, max_packet_size)
            .map_err(|e| match e {
                EndpointAllocError::EndpointOverflow => UsbError::EndpointOverflow,
                EndpointAllocError::InvalidEndpoint => UsbError::InvalidEndpoint,
                #[cfg(not(musb_fixed_fifo))]
                EndpointAllocError::BufferOverflow => UsbError::EndpointMemoryOverflow,
                EndpointAllocError::EpDirNotSupported => UsbError::InvalidEndpoint,
                EndpointAllocError::EpUsed => UsbError::InvalidEndpoint,
                EndpointAllocError::MaxPacketSizeBiggerThanEpFifoSize => UsbError::EndpointMemoryOverflow,
            })
            .map(|index| usb_device::endpoint::EndpointAddress::from_parts(index as usize, ep_dir))
    }

    fn enable(&mut self) {
        trace!("call enable");
        T::regs().faddr().write(|w| w.set_func_addr(0));
    }

    fn reset(&self) {
        trace!("call reset");
        T::regs().power().write(|w| w.set_suspend_mode(true));

        self.endpoints.iter().enumerate().for_each(|(index, ep)| {
            if ep.used_tx {
                trace!("call ep_tx_enable, index = {}", index);
                common_impl::ep_tx_enable::<T>(index as _, &ep.ep_conf);
            }
            if ep.used_rx {
                trace!("call ep_rx_enable, index = {}", index);
                common_impl::ep_rx_enable::<T>(index as _, &ep.ep_conf);
            }
        });

        self.control_state.set_state(ControlStateEnum::Idle);
        self.control_state.reset_tx_len();
    }

    fn set_device_address(&self, addr: u8) {
        trace!("call set_device_address: {}", addr);
        T::regs().faddr().write(|w| w.set_func_addr(addr));
    }

    fn write(
        &self,
        ep_addr: usb_device::endpoint::EndpointAddress,
        buf: &[u8],
    ) -> usb_device::Result<usize> {
        let index = ep_addr.index();
        trace!(
            "WRITE len = {}, index = {} ,control state = {:?}",
            buf.len(),
            index,
            self.control_state.get_state()
        );
        if buf.len() > self.endpoints[index].ep_conf.tx_max_packet_size as usize {
            return Err(UsbError::BufferOverflow);
        }
        with_indexed_ep::<T, _>(index, |regs| {
            let unready = if index == 0 {
                regs.csr0l().read().tx_pkt_rdy()
            } else {
                regs.txcsrl().read().tx_pkt_rdy()
            };
            if unready {
                return Err(UsbError::WouldBlock);
            }

            if buf.len() != 0 {
                buf.into_iter()
                    .for_each(|b| regs.fifo(index).write(|w| w.set_data(*b)));
            }

            if index == 0 {
                match self.control_state.get_state() {
                    ControlStateEnum::NodataPhase => {
                        if buf.len() != 0 {
                            panic!("NodataPhase, write buf.len() != 0");
                        }
                        trace!("NodataPhase, buf.len() = 0");
                        self.control_state.set_state(ControlStateEnum::Idle);
                        let flags = IRQ_EP_TX.load(Ordering::Acquire) | 1 as u16;
                        IRQ_EP_TX.store(flags, Ordering::Release);
                    }
                    ControlStateEnum::DataIn => {
                        self.control_state.decrease_tx_len(buf.len() as u32);
                        let last = if self.control_state.get_tx_len() == 0 {
                            self.control_state.set_state(ControlStateEnum::Idle);
                            // trace!("WRITE END, tx_len = 0, buf.len() = {}", buf.len());
                            true
                        } else if buf.len()
                            < self.endpoints[0].ep_conf.tx_max_packet_size as usize
                        {
                            // Last Package. include ZLP
                            self.control_state.set_state(ControlStateEnum::Idle);
                            self.control_state.reset_tx_len();
                            // trace!("WRITE END, buf.len() = {}", buf.len());
                            true
                        } else {
                            false
                        };
                        regs.csr0l().write(|w| {
                            w.set_tx_pkt_rdy(true);
                            w.set_data_end(last);
                        });
                    }
                    ControlStateEnum::Idle => {
                        if buf.len() != 0 {
                            panic!("Idle, but write buf.len() != 0");
                        }
                        // In complete
                        self.control_state.set_state(ControlStateEnum::Accepted);
                    }
                    _ => {
                        panic!(
                            "Writing, Invalid state: {:?}",
                            self.control_state.get_state()
                        );
                    }
                }
            } else {
                regs.txcsrl().modify(|w| w.set_tx_pkt_rdy(true));
            }
            Ok(())
        })?;
        trace!("WRITE OK");
        Ok(buf.len())
    }

    fn read(
        &self,
        ep_addr: usb_device::endpoint::EndpointAddress,
        buf: &mut [u8],
    ) -> usb_device::Result<usize> {
        let index = ep_addr.index();
        trace!("READ, buf.len() = {}, index = {}", buf.len(), index);

        let read_count = with_indexed_ep::<T, _>(index, |regs| {
            let unready = if index == 0 {
                !regs.csr0l().read().rx_pkt_rdy()
            } else {
                !regs.rxcsrl().read().rx_pkt_rdy()
            };
            if unready {
                // trace!("unready");
                return Err(UsbError::WouldBlock);
            }

            let read_count = if index == 0 {
                regs.count0().read().count() as u16
            } else {
                regs.rxcount().read().count() as u16
            };
            if index != 0
                && (read_count as usize > buf.len()
                    || read_count > self.endpoints[index].ep_conf.rx_max_packet_size)
            {
                common_impl::discard_rx_packet::<T>(index, read_count as usize);
                return Err(UsbError::BufferOverflow);
            }
            buf.into_iter()
                .take(read_count as _)
                .for_each(|b| *b = regs.fifo(index).read().data());
            if index == 0 {
                let mut data_end = false;
                match self.control_state.get_state() {
                    ControlStateEnum::Setup => {
                        assert!(read_count == 8);
                        let direction = buf[0] & 0x80;
                        let w_length = buf[6] as u16 | (buf[7] as u16) << 8;
                        if direction == 0 {
                            // OUT
                            if w_length == 0 {
                                data_end = true;
                                self.control_state.set_state(ControlStateEnum::NodataPhase);
                            } else {
                                self.control_state.set_state(ControlStateEnum::DataOut);
                                // self.control_state.set_rx_len(w_length as _);
                            }
                        } else {
                            // IN
                            if w_length == 0 {
                                data_end = true;
                                self.control_state.set_state(ControlStateEnum::NodataPhase);
                            } else {
                                self.control_state.set_state(ControlStateEnum::DataIn);
                                self.control_state.set_tx_len(w_length as _);
                            }
                        }
                    }
                    ControlStateEnum::DataOut => {
                        if (read_count as u32)
                            < self.endpoints[0].ep_conf.rx_max_packet_size as u32
                        {
                            // Last Package. include ZLP
                            data_end = true;
                            self.control_state.set_state(ControlStateEnum::Idle);
                            trace!("READ END, buf.len() = {}", buf.len());
                        }
                    }
                    _ => {
                        panic!(
                            "Unknown control state when reading: {:?}",
                            self.control_state.get_state()
                        );
                    }
                }
                regs.csr0l().write(|w| {
                    w.set_serviced_rx_pkt_rdy(true);
                    w.set_data_end(data_end);
                });
            } else {
                regs.rxcsrl().modify(|w| w.set_rx_pkt_rdy(false));
            }
            Ok(read_count)
        })?;

        trace!("READ OK, rx_len = {}", read_count);

        Ok(read_count as usize)
    }

    fn set_stalled(&self, ep_addr: usb_device::endpoint::EndpointAddress, stalled: bool) {
        let index = ep_addr.index();
        match ep_addr.direction() {
            UsbDirection::In => common_impl::ep_tx_stall::<T>(index as _, stalled),
            UsbDirection::Out => common_impl::ep_rx_stall::<T>(index as _, stalled),
        }
        if index == 0 {
            if stalled {
                self.control_state.set_state(ControlStateEnum::Idle);
                self.control_state.reset_tx_len();
            }
        }
    }

    fn is_stalled(&self, ep_addr: usb_device::endpoint::EndpointAddress) -> bool {
        match ep_addr.direction() {
            UsbDirection::In => common_impl::ep_tx_is_stalled::<T>(ep_addr.index() as _),
            UsbDirection::Out => common_impl::ep_rx_is_stalled::<T>(ep_addr.index() as _),
        }
    }

    fn suspend(&self) {}

    fn resume(&self) {}

    fn poll(&self) -> PollResult {
        let mut setup = false;

        common_impl::check_overrun::<T>();

        if IRQ_RESET.load(Ordering::Acquire) {
            IRQ_RESET.store(false, Ordering::Release);
            return PollResult::Reset;
        }
        if IRQ_RESUME.load(Ordering::Acquire) {
            IRQ_RESUME.store(false, Ordering::Release);
            return PollResult::Resume;
        }
        if IRQ_SUSPEND.load(Ordering::Acquire) {
            IRQ_SUSPEND.store(false, Ordering::Release);
            return PollResult::Suspend;
        }

        if IRQ_EP0.load(Ordering::Acquire) {
            with_indexed_ep::<T, _>(0, |regs| {
                let rx_pkt_rdy = regs.csr0l().read().rx_pkt_rdy();
                let tx_pkt_rdy = regs.csr0l().read().tx_pkt_rdy();

                match (rx_pkt_rdy, tx_pkt_rdy) {
                    (false, false) => {
                        IRQ_EP0.store(false, Ordering::Release);
                        match self.control_state.get_state() {
                            ControlStateEnum::DataIn => {
                                // interrupt generated due to a packet has been transmitted
                                let flags = IRQ_EP_TX.load(Ordering::Acquire) | 1u16;
                                IRQ_EP_TX.store(flags, Ordering::Release);
                            }
                            _ => {}
                        }
                    }
                    (true, _) => {
                        IRQ_EP0.store(false, Ordering::Release);
                        let count = regs.count0().read().count();

                        match self.control_state.get_state() {
                            ControlStateEnum::Idle => match count {
                                8 => {
                                    self.control_state.set_state(ControlStateEnum::Setup);
                                    regs.csr0l().write(|w| w.set_serviced_setup_end(true));
                                    setup = true;
                                }
                                _ => {
                                    warn!("setup packet not 8 bytes long, count = {}", count);
                                }
                            },
                            ControlStateEnum::DataOut => {
                                let flags = IRQ_EP_RX.load(Ordering::Acquire) | 1u16;
                                IRQ_EP_RX.store(flags, Ordering::Release);
                            }
                            ControlStateEnum::Accepted => {}
                            ControlStateEnum::DataIn => {
                                if regs.csr0l().read().setup_end() {
                                    warn!("setup end, count = {}", count);
                                    regs.csr0l().write(|w| w.set_serviced_setup_end(true));
                                    self.control_state.set_state(ControlStateEnum::Idle);
                                    self.control_state.reset_tx_len();

                                    match count {
                                        8 => {
                                            self.control_state.set_state(ControlStateEnum::Setup);
                                            setup = true;
                                        }
                                        _ => {
                                            warn!("setup packet not 8 bytes long, count = {}", count);
                                        }
                                    }
                                } else {
                                    warn!(
                                        "Unknown control state when reading: {:?}",
                                        self.control_state.get_state()
                                    );
                                }
                            }
                            _ => {
                                warn!(
                                    "Unknown control state when reading: {:?}",
                                    self.control_state.get_state()
                                );
                            }
                        }
                    }
                    (false, true) => {
                        IRQ_EP0.store(false, Ordering::Release);

                        // let flags = IRQ_EP_TX.load(Ordering::Acquire) | 1u16;
                        // IRQ_EP_TX.store(flags, Ordering::Release);
                    }
                }
            });
        }

        if self.control_state.get_state() == ControlStateEnum::Accepted {
            // // Ignore RX. This will be addressed in the next poll.
            let flags = IRQ_EP_RX.load(Ordering::Acquire);
            if flags & 1u16 != 0 {
                trace!("Accepted with IRQ_EP_RX != 0");
                IRQ_EP0.store(true, Ordering::Release);
                IRQ_EP_RX.store(flags & !1u16, Ordering::SeqCst);
            }

            let flags = IRQ_EP_TX.load(Ordering::Acquire) | 1u16;
            IRQ_EP_TX.store(flags, Ordering::Release);

            self.control_state.set_state(ControlStateEnum::Idle);
        }

        let rx_flags = IRQ_EP_RX.load(Ordering::Acquire);
        for index in BitIter(rx_flags) {
            let rdy = with_indexed_ep::<T, _>(index as usize, |regs| {
                if index == 0 {
                    regs.csr0l().read().rx_pkt_rdy()
                } else {
                    regs.rxcsrl().read().rx_pkt_rdy()
                }
            });
            // clean flags after packet was read, rx_pkt_rdy == false
            if !rdy {
                IRQ_EP_RX.store(rx_flags & !((1 << index) as u16), Ordering::SeqCst);
            }
        }
        let in_complete = IRQ_EP_TX.load(Ordering::Acquire);
        IRQ_EP_TX.store(0, Ordering::SeqCst);
        let out = IRQ_EP_RX.load(Ordering::Acquire);

        if in_complete != 0 || out != 0 || setup {
            PollResult::Data {
                ep_out: out,
                ep_in_complete: in_complete,
                ep_setup: if setup { 1 } else { 0 },
            }
        } else {
            PollResult::None
        }
    }

    fn force_reset(&self) -> usb_device::Result<()> {
        Err(UsbError::Unsupported)
    }

    const QUIRK_SET_ADDRESS_BEFORE_STATUS: bool = true;
}

static IRQ_RESET: AtomicBool = AtomicBool::new(false);
static IRQ_SUSPEND: AtomicBool = AtomicBool::new(false);
static IRQ_RESUME: AtomicBool = AtomicBool::new(false);

static IRQ_EP_TX: AtomicU16 = AtomicU16::new(0);
static IRQ_EP_RX: AtomicU16 = AtomicU16::new(0);
static IRQ_EP0: AtomicBool = AtomicBool::new(false);

#[inline(always)]
pub unsafe fn on_interrupt<T: MusbInstance>() {
    let intrusb = T::regs().intrusb().read();
    if intrusb.reset() {
        IRQ_RESET.store(true, Ordering::SeqCst);
    }
    if intrusb.suspend() {
        IRQ_SUSPEND.store(true, Ordering::SeqCst);
    }
    if intrusb.resume() {
        IRQ_RESUME.store(true, Ordering::SeqCst);
    }

    let intrtx = T::regs().intrtx().read();
    let intrrx = T::regs().intrrx().read();
    if intrtx.ep_tx(0) {
        IRQ_EP0.store(true, Ordering::SeqCst);
    }

    for index in 1..ENDPOINTS.len() {
        if intrtx.ep_tx(index) {
            let flags = IRQ_EP_TX.load(Ordering::Acquire) | (1 << index) as u16;
            IRQ_EP_TX.store(flags, Ordering::Release);
        }
        if intrrx.ep_rx(index) {
            let flags = IRQ_EP_RX.load(Ordering::Acquire) | (1 << index) as u16;
            IRQ_EP_RX.store(flags, Ordering::Release);
        }
    }
}

struct BitIter(u16);

impl Iterator for BitIter {
    type Item = u16;

    fn next(&mut self) -> Option<Self::Item> {
        match self.0.trailing_zeros() as u16 {
            16 => None,
            b => {
                self.0 &= !(1 << b);
                Some(b)
            }
        }
    }
}
