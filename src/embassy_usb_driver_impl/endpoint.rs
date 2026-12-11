use super::*;

fn enabled_mask(addr: EndpointAddress) -> &'static AtomicU16 {
    match addr.direction() {
        Direction::Out => &EP_RX_ENABLED,
        Direction::In => &EP_TX_ENABLED,
    }
}

fn waker(addr: EndpointAddress) -> &'static AtomicWaker {
    match addr.direction() {
        Direction::Out => &EP_RX_WAKERS[addr.index()],
        Direction::In => &EP_TX_WAKERS[addr.index()],
    }
}

pub(super) fn is_enabled(addr: EndpointAddress) -> bool {
    addr.index() < ENDPOINTS.len()
        && enabled_mask(addr).load(Ordering::Acquire) & (1 << addr.index()) != 0
}

pub(super) fn set_enabled(addr: EndpointAddress, enabled: bool) {
    let mask = enabled_mask(addr);
    let bit = 1 << addr.index();
    let flags = mask.load(Ordering::Acquire) & !bit;
    mask.store(flags | if enabled { bit } else { 0 }, Ordering::Release);
    waker(addr).wake();
}

pub(super) fn set_stalled<T: MusbInstance>(addr: EndpointAddress, stalled: bool) {
    match addr.direction() {
        Direction::Out => common_impl::ep_rx_stall::<T>(addr.index() as u8, stalled),
        Direction::In => common_impl::ep_tx_stall::<T>(addr.index() as u8, stalled),
    }
    waker(addr).wake();
}

pub(super) fn is_stalled<T: MusbInstance>(addr: EndpointAddress) -> bool {
    match addr.direction() {
        Direction::Out => common_impl::ep_rx_is_stalled::<T>(addr.index() as u8),
        Direction::In => common_impl::ep_tx_is_stalled::<T>(addr.index() as u8),
    }
}

/// USB endpoint.
pub struct Endpoint<'d, T: MusbInstance, D> {
    pub(super) _phantom: PhantomData<(&'d mut T, D)>,
    pub(super) info: EndpointInfo,
}

impl<T: MusbInstance, D: Dir> driver::Endpoint for Endpoint<'_, T, D> {
    fn info(&self) -> EndpointInfo {
        self.info
    }

    async fn wait_enabled(&mut self) {
        poll_fn(|cx| {
            waker(self.info.addr).register(cx.waker());
            if is_enabled(self.info.addr) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }

    fn is_enabled(&self) -> bool {
        is_enabled(self.info.addr)
    }

    async fn set_stalled(&mut self, stalled: bool) {
        if matches!(
            self.info.ep_type,
            EndpointType::Bulk | EndpointType::Interrupt
        ) {
            set_stalled::<T>(self.info.addr, stalled);
        }
    }

    fn is_stalled(&self) -> bool {
        matches!(
            self.info.ep_type,
            EndpointType::Bulk | EndpointType::Interrupt
        ) && is_stalled::<T>(self.info.addr)
    }
}

impl<T: MusbInstance> Endpoint<'_, T, Out> {
    async fn read_packet(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let index = self.info.addr.index();
        let regs = T::regs();
        poll_fn(|cx| {
            EP_RX_WAKERS[index].register(cx.waker());
            if !is_enabled(self.info.addr) {
                return Poll::Ready(Err(EndpointError::Disabled));
            }

            regs.index().write(|w| w.set_index(index as _));
            if !regs.rxcsrl().read().rx_pkt_rdy() {
                return Poll::Pending;
            }

            let count = usize::from(regs.rxcount().read().count());
            let result = if count <= buf.len() && count <= usize::from(self.info.max_packet_size) {
                for byte in &mut buf[..count] {
                    *byte = regs.fifo(index).read().data();
                }
                Ok(count)
            } else {
                // Discard the oversized packet so the next transfer can proceed.
                for _ in 0..count {
                    regs.fifo(index).read();
                }
                Err(EndpointError::BufferOverflow)
            };
            regs.rxcsrl().modify(|w| w.set_rx_pkt_rdy(false));
            Poll::Ready(result)
        })
        .await
    }
}

impl<T: MusbInstance> driver::EndpointOut for Endpoint<'_, T, Out> {
    async fn read_transfer(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let max_packet_size = usize::from(self.info.max_packet_size);
        let mut received = 0;
        loop {
            let count = self.read_packet(&mut buf[received..]).await?;
            received += count;
            if self.info.ep_type == EndpointType::Isochronous
                || count < max_packet_size
                || received == buf.len()
            {
                return Ok(received);
            }
        }
    }
}

impl<T: MusbInstance> Endpoint<'_, T, In> {
    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), EndpointError> {
        let index = self.info.addr.index();
        let regs = T::regs();
        poll_fn(|cx| {
            EP_TX_WAKERS[index].register(cx.waker());
            if !is_enabled(self.info.addr) {
                return Poll::Ready(Err(EndpointError::Disabled));
            }

            regs.index().write(|w| w.set_index(index as _));
            if regs.txcsrl().read().tx_pkt_rdy() {
                return Poll::Pending;
            }

            for &byte in packet {
                regs.fifo(index).write(|w| w.set_data(byte));
            }
            regs.txcsrl().modify(|w| w.set_tx_pkt_rdy(true));
            Poll::Ready(Ok(()))
        })
        .await
    }
}

impl<T: MusbInstance> driver::EndpointIn for Endpoint<'_, T, In> {
    async fn write_transfer(&mut self, buf: &[u8], needs_zlp: bool) -> Result<(), EndpointError> {
        let max_packet_size = usize::from(self.info.max_packet_size);
        if self.info.ep_type == EndpointType::Isochronous {
            if buf.len() > max_packet_size {
                return Err(EndpointError::BufferOverflow);
            }
            return self.write_packet(buf).await;
        }

        for packet in buf.chunks(max_packet_size) {
            self.write_packet(packet).await?;
        }
        if buf.is_empty() || (needs_zlp && buf.len() % max_packet_size == 0) {
            self.write_packet(&[]).await?;
        }
        Ok(())
    }
}
