use super::*;
use crate::alloc_endpoint::EndpointAllocator;

/// MUSB driver.
pub struct MusbDriver<'d, T: MusbInstance> {
    phantom: PhantomData<&'d mut T>,
    ep_allocator: EndpointAllocator,
}

impl<'d, T: MusbInstance> MusbDriver<'d, T> {
    /// Create a new USB driver.
    pub fn new() -> Self {
        let regs = T::regs();
        regs.index().write(|w| w.set_index(0));

        // Initialize the bus so that it signals that power is available
        BUS_WAKER.wake();

        Self {
            phantom: PhantomData,
            ep_allocator: EndpointAllocator::new(),
        }
    }

    pub fn alloc_endpoint<D: Dir>(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Endpoint<'d, T, D>, driver::EndpointAllocError> {
        if ep_type == EndpointType::Control {
            return Err(driver::EndpointAllocError);
        }
        self.alloc_endpoint_inner(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn alloc_endpoint_inner<D: Dir>(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Endpoint<'d, T, D>, driver::EndpointAllocError> {
        trace!(
            "musb/alloc_ep: allocating type={:?} mps={:?} interval_ms={}, dir={:?}",
            ep_type,
            max_packet_size,
            interval_ms,
            D::dir()
        );

        if ep_addr.is_some_and(|addr| addr.direction() != D::dir()) {
            return Err(driver::EndpointAllocError);
        }

        let requested = ep_addr.map(|addr| addr.index());
        let index = self
            .ep_allocator
            .allocate(ep_type, requested, D::dir(), max_packet_size)
            .map_err(|_| driver::EndpointAllocError)?;

        Ok(Endpoint {
            _phantom: PhantomData,
            info: EndpointInfo {
                addr: EndpointAddress::from_parts(index, D::dir()),
                ep_type,
                max_packet_size,
                interval_ms,
            },
        })
    }

    pub fn start(
        mut self,
        control_max_packet_size: u16,
    ) -> (crate::Bus<'d, T>, crate::ControlPipe<'d, T>) {
        let ep_out = self
            .alloc_endpoint_inner(EndpointType::Control, Some(0x00.into()), control_max_packet_size, 0)
            .unwrap();
        let ep_in = self
            .alloc_endpoint_inner(EndpointType::Control, Some(0x80.into()), control_max_packet_size, 0)
            .unwrap();

        trace!("musb driver: start");

        (
            Bus {
                phantom: PhantomData,
                ep_allocator: self.ep_allocator,
                inited: false,
            },
            ControlPipe {
                _phantom: PhantomData,
                max_packet_size: control_max_packet_size,
                reset_gen: 0,
                ep_out,
                ep_in,
            },
        )
    }
}

impl<'d, T: MusbInstance> driver::Driver<'d> for MusbDriver<'d, T> {
    type EndpointOut = Endpoint<'d, T, Out>;
    type EndpointIn = Endpoint<'d, T, In>;
    type ControlPipe = ControlPipe<'d, T>;
    type Bus = Bus<'d, T>;

    fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<driver::EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointIn, driver::EndpointAllocError> {
        self.alloc_endpoint(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn alloc_endpoint_out(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<driver::EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointOut, driver::EndpointAllocError> {
        self.alloc_endpoint(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn start(self, control_max_packet_size: u16) -> (Self::Bus, Self::ControlPipe) {
        self.start(control_max_packet_size)
    }
}
