use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RxState {
    Idle,
    Setup,
    Receiving,
    LastPacket,
}

pub(super) struct ControlPipe {
    pub(super) max_packet_size: usize,
    generation: u8,
    // Keep SETUP pending until the stack begins the data or status stage, and
    // keep the final OUT packet pending until the stack accepts or rejects it.
    rx: RxState,
}

impl ControlPipe {
    pub(super) fn new(max_packet_size: u16) -> Self {
        Self {
            max_packet_size: usize::from(max_packet_size),
            generation: 0,
            rx: RxState::Idle,
        }
    }

    pub(super) fn reset(&mut self) {
        self.rx = RxState::Idle;
    }

    pub(super) fn take_setup<T: MusbInstance>(&mut self) -> Option<[u8; 8]> {
        let regs = T::regs();
        let generation = CONTROL_GEN.load(Ordering::Acquire);
        regs.index().write(|w| w.set_index(0));
        let csr = regs.csr0l().read();
        if csr.sent_stall() || csr.setup_end() {
            regs.csr0l()
                .write(|w| w.set_serviced_setup_end(csr.setup_end()));
        }
        if csr.sent_stall() || csr.setup_end() {
            self.reset();
        }
        if self.rx != RxState::Idle || !regs.csr0l().read().rx_pkt_rdy() {
            return None;
        }

        if regs.count0().read().count() != 8 {
            regs.csr0l().write(|w| {
                w.set_serviced_rx_pkt_rdy(true);
                w.set_send_stall(true);
            });
            return None;
        }

        let mut setup = [0; 8];
        for byte in &mut setup {
            *byte = regs.fifo(0).read().data();
        }
        self.generation = generation;
        self.rx = RxState::Setup;
        Some(setup)
    }

    fn aborted<T: MusbInstance>(&self) -> bool {
        let regs = T::regs();
        regs.index().write(|w| w.set_index(0));
        let csr = regs.csr0l().read();
        CONTROL_GEN.load(Ordering::Acquire) != self.generation
            || csr.setup_end()
            || csr.sent_stall()
    }

    fn begin_data<T: MusbInstance>(&mut self, rx: RxState) -> Result<(), EndpointDisabledError> {
        if self.aborted::<T>() {
            return Err(EndpointDisabledError);
        }
        T::regs().csr0l().write(|w| w.set_serviced_rx_pkt_rdy(true));
        self.rx = rx;
        Ok(())
    }

    pub(super) async fn data_out<T: MusbInstance>(
        &mut self,
        buf: &mut [u8],
    ) -> Result<usize, EndpointError> {
        self.begin_data::<T>(RxState::Receiving)?;
        let regs = T::regs();
        let mut received = 0;
        loop {
            let count = poll_fn(|cx| {
                BUS_WAKER.register(cx.waker());
                if self.aborted::<T>() {
                    return Poll::Ready(Err(EndpointError::Disabled));
                }
                if !regs.csr0l().read().rx_pkt_rdy() {
                    return Poll::Pending;
                }

                let count = usize::from(regs.count0().read().count());
                let remaining = &mut buf[received..];
                if count > self.max_packet_size || count > remaining.len() {
                    self.rx = RxState::LastPacket;
                    self.reject::<T>();
                    return Poll::Ready(Err(EndpointError::BufferOverflow));
                }
                for byte in &mut remaining[..count] {
                    *byte = regs.fifo(0).read().data();
                }

                if count < self.max_packet_size || count == remaining.len() {
                    self.rx = RxState::LastPacket;
                } else {
                    regs.csr0l().write(|w| w.set_serviced_rx_pkt_rdy(true));
                }
                Poll::Ready(Ok(count))
            })
            .await?;
            received += count;
            if self.rx == RxState::LastPacket {
                return Ok(received);
            }
        }
    }

    pub(super) async fn data_in<T: MusbInstance>(
        &mut self,
        data: &[u8],
        needs_zlp: bool,
    ) -> Result<(), EndpointDisabledError> {
        self.begin_data::<T>(RxState::Idle)?;
        let append_zlp = needs_zlp && !data.is_empty() && data.len() % self.max_packet_size == 0;
        let mut packets = data.chunks(self.max_packet_size).peekable();
        while let Some(packet) = packets.next() {
            self.write_packet::<T>(packet, !append_zlp && packets.peek().is_none())
                .await?;
        }
        if data.is_empty() || append_zlp {
            self.write_packet::<T>(&[], true).await?;
        }
        Ok(())
    }

    async fn write_packet<T: MusbInstance>(
        &self,
        packet: &[u8],
        last: bool,
    ) -> Result<(), EndpointDisabledError> {
        let regs = T::regs();
        poll_fn(|cx| {
            BUS_WAKER.register(cx.waker());
            if self.aborted::<T>() {
                return Poll::Ready(Err(EndpointDisabledError));
            }
            let csr = regs.csr0l().read();
            if csr.rx_pkt_rdy() {
                return Poll::Ready(Err(EndpointDisabledError));
            }
            if csr.tx_pkt_rdy() {
                return Poll::Pending;
            }

            for &byte in packet {
                regs.fifo(0).write(|w| w.set_data(byte));
            }
            // DATAEND makes the controller handle the OUT status stage.
            regs.csr0l().write(|w| {
                w.set_tx_pkt_rdy(true);
                w.set_data_end(last);
            });
            Poll::Ready(Ok(()))
        })
        .await
    }

    pub(super) fn accept<T: MusbInstance>(&mut self) {
        if !self.aborted::<T>() {
            T::regs().csr0l().write(|w| {
                w.set_serviced_rx_pkt_rdy(matches!(self.rx, RxState::Setup | RxState::LastPacket));
                w.set_data_end(true);
            });
            self.reset();
        }
    }

    pub(super) fn reject<T: MusbInstance>(&mut self) {
        if !self.aborted::<T>() {
            T::regs().csr0l().write(|w| {
                w.set_serviced_rx_pkt_rdy(matches!(self.rx, RxState::Setup | RxState::LastPacket));
                w.set_send_stall(true);
            });
            self.reset();
        }
    }

    pub(super) async fn accept_set_address<T: MusbInstance>(&mut self, addr: u8) {
        if self.aborted::<T>() {
            return;
        }

        let regs = T::regs();
        // Leave DATAEND clear so SETUPEND signals the status stage.
        regs.csr0l().write(|w| w.set_serviced_rx_pkt_rdy(true));
        self.reset();
        poll_fn(|cx| {
            BUS_WAKER.register(cx.waker());
            if CONTROL_GEN.load(Ordering::Acquire) != self.generation {
                return Poll::Ready(());
            }

            regs.index().write(|w| w.set_index(0));
            let csr = regs.csr0l().read();
            if csr.rx_pkt_rdy() || csr.sent_stall() {
                return Poll::Ready(());
            }
            if !csr.setup_end() {
                return Poll::Pending;
            }

            regs.csr0l().write(|w| w.set_serviced_setup_end(true));
            regs.faddr().write(|w| w.set_func_addr(addr));
            Poll::Ready(())
        })
        .await
    }
}
