use super::*;

/// USB endpoint.
pub struct Endpoint<'d, T: MusbInstance, D> {
    pub(super) _phantom: PhantomData<(&'d mut T, D)>,
    pub(super) info: EndpointInfo,
}

// impl<'d, T: MusbInstance, > driver::Endpoint for Endpoint<'d, T, In> {
impl<'d, T: MusbInstance, D: Dir> driver::Endpoint for Endpoint<'d, T, D> {
    fn info(&self) -> &EndpointInfo {
        &self.info
    }

    async fn wait_enabled(&mut self) {
        let _ = poll_fn(|cx| {
            let index = self.info.addr.index();

            let enabled = match self.info.addr.direction() {
                Direction::Out => {
                    EP_RX_WAKERS[index].register(cx.waker());
                    EP_RX_ENABLED.load(Ordering::Acquire) & ((1 << index) as u16) != 0
                }
                Direction::In => {
                    EP_TX_WAKERS[index].register(cx.waker());
                    EP_TX_ENABLED.load(Ordering::Acquire) & ((1 << index) as u16) != 0
                }
            };
            if enabled {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        trace!("musb/ep: endpoint {:#X} wait enabled OK", self.info.addr);
    }
}

impl<'d, T: MusbInstance> driver::EndpointOut for Endpoint<'d, T, Out> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        trace!("musb/ep: read waiting, buf.len() = {}", buf.len());
        let index = self.info.addr.index();

        let read_count = poll_fn(|cx| {
            EP_RX_WAKERS[index].register(cx.waker());
            if EP_RX_ENABLED.load(Ordering::Acquire) & ((1 << index) as u16) == 0 {
                return Poll::Ready(Err(EndpointError::Disabled));
            }
            with_indexed_ep::<T, _>(index, |regs| {
                if !regs.rxcsrl().read().rx_pkt_rdy() {
                    return Poll::Pending;
                }
                let read_count = usize::from(regs.rxcount().read().count());
                if read_count > buf.len() || read_count > usize::from(self.info.max_packet_size) {
                    common_impl::discard_rx_packet::<T>(index, read_count);
                    return Poll::Ready(Err(EndpointError::BufferOverflow));
                }
                buf.iter_mut()
                    .take(read_count)
                    .for_each(|b| *b = regs.fifo(index).read().data());
                regs.rxcsrl().modify(|w| w.set_rx_pkt_rdy(false));
                Poll::Ready(Ok(read_count))
            })
        })
        .await?;

        trace!("musb/ep: read ok, rx_len = {}", read_count);
        Ok(read_count)
    }
}

impl<'d, T: MusbInstance> driver::EndpointIn for Endpoint<'d, T, In> {
    async fn write(&mut self, buf: &[u8]) -> Result<(), EndpointError> {
        if buf.len() > self.info.max_packet_size as usize {
            return Err(EndpointError::BufferOverflow);
        }

        let index = self.info.addr.index();

        trace!("musb/ep: write waiting len = {}", buf.len());

        poll_fn(|cx| {
            EP_TX_WAKERS[index].register(cx.waker());
            if EP_TX_ENABLED.load(Ordering::Acquire) & ((1 << index) as u16) == 0 {
                return Poll::Ready(Err(EndpointError::Disabled));
            }
            with_indexed_ep::<T, _>(index, |regs| {
                if regs.txcsrl().read().tx_pkt_rdy() {
                    return Poll::Pending;
                }
                buf.iter()
                    .for_each(|b| regs.fifo(index).write(|w| w.set_data(*b)));
                regs.txcsrl().modify(|w| w.set_tx_pkt_rdy(true));
                Poll::Ready(Ok(()))
            })
        })
        .await?;

        trace!("musb/ep: write ok");
        Ok(())
    }
}
