use embassy_usb_driver::EndpointType;

use crate::alloc_endpoint::EndpointConfig;
use crate::regs::regs::{Intrrxe, Intrtxe};
#[cfg(musb_shared_fifo)]
use crate::regs::vals::EndpointDirection;
use crate::{trace, warn, MusbInstance};
use crate::info::ENDPOINTS;

/// Run `f` with `INDEX` selected to `index` inside a critical section so
/// concurrent tasks or interrupts cannot switch the selected endpoint.
#[inline]
pub fn with_indexed_ep<T: MusbInstance, R>(
    index: usize,
    f: impl FnOnce(crate::regs::Usb) -> R,
) -> R {
    critical_section::with(|_| {
        let regs = T::regs();
        regs.index().write(|w| w.set_index(index as u8));
        f(regs)
    })
}

pub fn bus_init<T: MusbInstance>() {
    T::regs().intrusbe().write(|w| {
        w.set_reset_enable(true);
        w.set_suspend_enable(true);
        w.set_resume_enable(true);
    });

    T::regs().intrrxe().write_value(Intrrxe(0xFE));
    T::regs().intrtxe().write_value(Intrtxe(0xFF));
}

pub fn ep_tx_stall<T: MusbInstance>(index: u8, stalled: bool) {
    with_indexed_ep::<T, _>(index as usize, |regs| {
        if index == 0 {
            regs.csr0l().write(|w| {
                w.set_send_stall(stalled);
                // TODO
                // if stalled { w.set_serviced_tx_pkt_rdy(true); }
            });
        } else {
            regs.txcsrl().write(|w| {
                w.set_send_stall(stalled);
                if !stalled {
                    w.set_sent_stall(false);
                    w.set_clr_data_tog(true);
                }
            });
        }
    });
}

#[inline]
pub fn ep_rx_stall<T: MusbInstance>(index: u8, stalled: bool) {
    with_indexed_ep::<T, _>(index as usize, |regs| {
        if index == 0 {
            regs.csr0l().write(|w| {
                w.set_send_stall(stalled);
                if stalled {
                    w.set_serviced_rx_pkt_rdy(true);
                }
            });
        } else {
            regs.rxcsrl().write(|w| {
                w.set_send_stall(stalled);
                if !stalled {
                    w.set_sent_stall(false);
                    w.set_clr_data_tog(true);
                }
            });
        }
    });
}

#[inline]
pub fn ep_rx_is_stalled<T: MusbInstance>(index: u8) -> bool {
    with_indexed_ep::<T, _>(index as usize, |regs| {
        if index == 0 {
            // TODO: py32 offiial CherryUsb port returns false directly for EP0
            regs.csr0l().read().send_stall()
        } else {
            regs.rxcsrl().read().send_stall()
        }
    })
}

#[inline]
pub fn ep_tx_is_stalled<T: MusbInstance>(index: u8) -> bool {
    with_indexed_ep::<T, _>(index as usize, |regs| {
        if index == 0 {
            // TODO: py32 offiial CherryUsb port returns false directly for EP0
            regs.csr0l().read().send_stall()
        } else {
            regs.txcsrl().read().send_stall()
        }
    })
}

pub fn ep_tx_enable<T: MusbInstance>(index: u8, config: &EndpointConfig) {
    #[cfg(not(musb_fixed_fifo))]
    trace!(
        "musb/ep_enable: Enabling TX endpoint {}: max_packet_size={}, fifo_size_bits={}, fifo_addr_8bytes={}, ep_type={:?}",
        index,
        config.tx_max_packet_size,
        config.tx_fifo_size_bits,
        config.tx_fifo_addr_8bytes,
        config.ep_type
    );
    #[cfg(musb_fixed_fifo)]
    trace!(
        "musb/ep_enable: Enabling TX endpoint {}: max_packet_size={}, ep_type={:?}",
        index,
        config.tx_max_packet_size,
        config.ep_type
    );

    with_indexed_ep::<T, _>(index as usize, |regs| {
        if index == 0 {
            regs.intrtxe().modify(|w| w.set_ep_txe(0, true));
            regs.csr0l().modify(|w| {
                w.set_serviced_rx_pkt_rdy(true);
                w.set_serviced_setup_end(true);
            });
            #[cfg(not(musbfsfc))]
            regs.csr0h().modify(|w| {
                w.set_flush_fifo(true);
            });
        } else {
            regs.intrtxe().modify(|w| w.set_ep_txe(index as _, true));
        }

        // T::regs().txcsrh().write(|w| {
        //     w.set_auto_set(true);
        // });

        // TODO: DMA

        if index != 0 {
            // This logic is only compiled when we are NOT using fixed FIFOs.
            #[cfg(not(musb_fixed_fifo))]
            {
                regs.tx_fifo_sz().write(|w| {
                    let size_code = (config.tx_fifo_size_bits - 3) as u8;
                    w.set_sz(size_code);
                    w.set_dpb(false);
                });
                regs.tx_fifo_add()
                    .write(|w| w.set_add(config.tx_fifo_addr_8bytes));
            }

            cfg_if::cfg_if! {
                if #[cfg(musbfsfc)] {
                    if config.tx_max_packet_size % 8 != 0 {
                        warn!("MUSBFSFC TX max packet size must be a multiple of 8 bytes, rounding up to {} bytes",
                            ((config.tx_max_packet_size + 7) / 8) * 8
                        );
                    }

                    // MUSBFSFC encodes MAXP in units of 8 bytes.
                    regs.txmaxp()
                        .write(|w| w.set_maxp(((config.tx_max_packet_size + 7) / 8) as _));
                } else {
                    // The std layout encodes MAXP in bytes.
                    regs.txmaxp()
                        .write(|w| w.set_maxp(config.tx_max_packet_size));
                }
            }

            regs.txcsrl().write(|w| {
                w.set_clr_data_tog(true);
            });

            regs.txcsrh().modify(|w| {
                w.set_iso(config.ep_type == EndpointType::Isochronous);
                #[cfg(musb_shared_fifo)]
                w.set_mode(EndpointDirection::Tx);
            });

            if regs.txcsrl().read().fifo_not_empty() {
                regs.txcsrl().modify(|w| w.set_flush_fifo(true));
                regs.txcsrl().modify(|w| w.set_flush_fifo(true));
            }
        }
    });
}

pub fn ep_rx_enable<T: MusbInstance>(index: u8, config: &EndpointConfig) {
    #[cfg(not(musb_fixed_fifo))]
    trace!(
        "musb/ep_enable: Enabling RX endpoint {}: max_packet_size={}, fifo_size_bits={}, fifo_addr_8bytes={}, ep_type={:?}",
        index,
        config.rx_max_packet_size,
        config.rx_fifo_size_bits,
        config.rx_fifo_addr_8bytes,
        config.ep_type
    );
    #[cfg(musb_fixed_fifo)]
    trace!(
        "musb/ep_enable: Enabling RX endpoint {}: max_packet_size={}, ep_type={:?}",
        index,
        config.rx_max_packet_size,
        config.ep_type
    );

    with_indexed_ep::<T, _>(index as usize, |regs| {
        if index == 0 {
            regs.intrtxe().modify(|w|
                // EP0 has only one interrupt enable register
                w.set_ep_txe(0, true));
            regs.csr0l().modify(|w| {
                w.set_serviced_rx_pkt_rdy(true);
                w.set_serviced_setup_end(true);
            });
            #[cfg(not(musbfsfc))]
            regs.csr0h().modify(|w| {
                w.set_flush_fifo(true);
            });
        } else {
            regs.intrrxe().modify(|w| w.set_ep_rxe(index as _, true));

            // T::regs().rxcsrh().write(|w| {
            //     w.set_auto_clear(true);
            // });

            #[cfg(not(musb_fixed_fifo))]
            {
                regs.rx_fifo_sz().write(|w| {
                    let size_code = (config.rx_fifo_size_bits - 3) as u8;
                    w.set_sz(size_code);
                    w.set_dpb(false);
                });
                regs.rx_fifo_add()
                    .write(|w| w.set_add(config.rx_fifo_addr_8bytes));
            }

            cfg_if::cfg_if! {
                if #[cfg(musbfsfc)] {
                    if config.rx_max_packet_size % 8 != 0 {
                        warn!("MUSBFSFC RX max packet size must be a multiple of 8 bytes, rounding up to {} bytes",
                            ((config.rx_max_packet_size + 7) / 8) * 8
                        );
                    }
                    // MUSBFSFC encodes MAXP in units of 8 bytes.
                    regs.rxmaxp()
                        .write(|w| w.set_maxp(((config.rx_max_packet_size + 7) / 8) as _));
                } else {
                    regs.rxmaxp()
                        .write(|w| w.set_maxp(config.rx_max_packet_size));
                }
            }

            regs.rxcsrl().write(|w| {
                w.set_clr_data_tog(true);
            });

            #[cfg(musb_shared_fifo)]
            regs.txcsrh().write(|w| w.set_mode(EndpointDirection::Rx));

            //TODO: DMA

            if config.ep_type == EndpointType::Isochronous {
                regs.rxcsrh().write(|w| {
                    w.set_iso(true);
                });
            }

            if regs.rxcsrl().read().rx_pkt_rdy() {
                regs.rxcsrl().modify(|w| w.set_flush_fifo(true));
                regs.rxcsrl().modify(|w| w.set_flush_fifo(true));
            }
        }
    });
}

pub fn discard_rx_packet<T: MusbInstance>(index: usize, count: usize) {
    with_indexed_ep::<T, _>(index, |regs| {
        for _ in 0..count {
            regs.fifo(index).read();
        }
        regs.rxcsrl().modify(|w| w.set_rx_pkt_rdy(false));
    });
}

#[allow(unused)]
pub fn check_overrun<T: MusbInstance>() {
    for index in 1..ENDPOINTS.len() {
        let (underrun, overrun) = with_indexed_ep::<T, _>(index, |regs| {
            let underrun = regs.txcsrl().read().under_run();
            if underrun {
                regs.txcsrl().modify(|w| w.set_under_run(false));
            }
            let overrun = regs.rxcsrl().read().over_run();
            if overrun {
                regs.rxcsrl().modify(|w| w.set_over_run(false));
            }
            (underrun, overrun)
        });
        if underrun {
            warn!("Underrun: ep {}", index);
        }
        if overrun {
            warn!("Overrun: ep {}", index);
        }
    }
}

#[cfg(not(musbfsfc))]
pub fn endpoint_set_rx_dualpacket_enabled<T: MusbInstance>(index: u8, enabled: bool) {
    let regs = T::regs();
    if index == 0 {
        // should panic?
        warn!("EP0 does not support dual packet mode");
    } else {
        regs.rx_dpktbufdis()
            .modify(|w| w.set_dis(index as _,!enabled));
    }
}

#[cfg(not(musbfsfc))]
pub fn endpoint_set_tx_dualpacket_enabled<T: MusbInstance>(index: u8, enabled: bool) {
    let regs = T::regs();
    if index == 0 {
        // should panic?
        warn!("EP0 does not support dual packet mode");
    } else {
        regs.tx_dpktbufdis()
            .modify(|w| w.set_dis(index as _, !enabled));
    }
}

#[cfg(not(musbfsfc))]
pub fn endpoints_set_rx_dualpacket_enabled<T: MusbInstance>(index_bits: u16) {
    use crate::regs::regs::Dpktbufdis;
    let regs = T::regs();
    let bits = (!index_bits) & 0xFFE; // clear EP0 bit
    regs.rx_dpktbufdis().write_value(Dpktbufdis(bits));
}

#[cfg(not(musbfsfc))]
pub fn endpoints_set_tx_dualpacket_enabled<T: MusbInstance>(index_bits: u16) {
    use crate::regs::regs::Dpktbufdis;
    let regs = T::regs();
    let bits = (!index_bits) & 0xFFE; // clear EP0 bit
    regs.tx_dpktbufdis().write_value(Dpktbufdis(bits));
}
