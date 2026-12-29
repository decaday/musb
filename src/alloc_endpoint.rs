//! Endpoint selection and FIFO allocation for one MUSB controller.

pub use embassy_usb_driver::{Direction, EndpointType};

#[cfg(not(musb_fixed_fifo))]
use crate::info::TOTAL_FIFO_SIZE;
use crate::info::{EpDirection, ENDPOINTS};

const EP0_FIFO_BYTES: u16 = 64;

/// Configuration for one direction of an endpoint.
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Debug, Clone, Copy)]
pub struct EndpointConfig {
    pub(crate) ep_type: EndpointType,
    pub(crate) max_packet_size: u16,
    /// FIFOSZ encodes log2 of the number of 8-byte units.
    #[cfg(not(musb_fixed_fifo))]
    pub(crate) fifo_size_code: u8,
    #[cfg(not(musb_fixed_fifo))]
    pub(crate) fifo_addr_8bytes: u16,
}

impl EndpointConfig {
    pub const fn ep_type(&self) -> EndpointType {
        self.ep_type
    }

    pub const fn max_packet_size(&self) -> u16 {
        self.max_packet_size
    }
}

#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointAllocError {
    EndpointOverflow,
    InvalidEndpoint,
    DirectionNotSupported,
    EndpointInUse,
    MaxPacketSizeExceeded,
    #[cfg(not(musb_fixed_fifo))]
    BufferOverflow,
}

/// Tracks the endpoint directions and FIFO space reserved by a driver.
pub struct EndpointAllocator {
    tx: [Option<EndpointConfig>; ENDPOINTS.len()],
    rx: [Option<EndpointConfig>; ENDPOINTS.len()],
    #[cfg(not(musb_fixed_fifo))]
    next_fifo_addr_8bytes: u16,
}

impl Default for EndpointAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl EndpointAllocator {
    pub const fn new() -> Self {
        Self {
            tx: [None; ENDPOINTS.len()],
            rx: [None; ENDPOINTS.len()],
            // Both directions of EP0 share the first 64 bytes, even with a smaller MAXP.
            #[cfg(not(musb_fixed_fifo))]
            next_fifo_addr_8bytes: EP0_FIFO_BYTES / 8,
        }
    }

    /// Returns `None` for an unallocated direction or an out-of-range index.
    pub fn config(&self, index: usize, dir: Direction) -> Option<&EndpointConfig> {
        let configs = match dir {
            Direction::In => &self.tx,
            Direction::Out => &self.rx,
        };
        configs.get(index)?.as_ref()
    }

    /// Reserve one endpoint direction. Errors leave all reservations unchanged.
    /// Control transfers require an explicit request for endpoint zero.
    pub fn allocate(
        &mut self,
        ep_type: EndpointType,
        requested: Option<usize>,
        dir: Direction,
        max_packet_size: u16,
    ) -> Result<usize, EndpointAllocError> {
        let index = self.select_endpoint(ep_type, requested, dir, max_packet_size)?;

        #[cfg(not(musb_fixed_fifo))]
        let (fifo_size_code, fifo_addr_8bytes) = if index == 0 {
            ((EP0_FIFO_BYTES / 8).ilog2() as u8, 0)
        } else {
            let units = max_packet_size.div_ceil(8).next_power_of_two();
            let start = self.next_fifo_addr_8bytes;
            let end = start + units;
            if end > TOTAL_FIFO_SIZE / 8 {
                return Err(EndpointAllocError::BufferOverflow);
            }
            self.next_fifo_addr_8bytes = end;
            (units.ilog2() as u8, start)
        };

        let slots = match dir {
            Direction::In => &mut self.tx,
            Direction::Out => &mut self.rx,
        };
        slots[index] = Some(EndpointConfig {
            ep_type,
            max_packet_size,
            #[cfg(not(musb_fixed_fifo))]
            fifo_size_code,
            #[cfg(not(musb_fixed_fifo))]
            fifo_addr_8bytes,
        });
        Ok(index)
    }

    fn select_endpoint(
        &self,
        ep_type: EndpointType,
        requested: Option<usize>,
        dir: Direction,
        max_packet_size: u16,
    ) -> Result<usize, EndpointAllocError> {
        use EndpointAllocError::*;

        let is_ep0 = requested == Some(0);
        let is_control = ep_type == EndpointType::Control;
        // A full-speed packet carries at most 1023 bytes.
        if !(1..=1023).contains(&max_packet_size) || is_ep0 != is_control {
            return Err(InvalidEndpoint);
        }

        let opposite = match dir {
            Direction::In => Direction::Out,
            Direction::Out => Direction::In,
        };
        let check = |index: usize, allow_fallback: bool| {
            let info = ENDPOINTS.get(index).ok_or(InvalidEndpoint)?;
            if max_packet_size > info.max_packet_size
                || (index == 0 && max_packet_size > EP0_FIFO_BYTES)
            {
                return Err(MaxPacketSizeExceeded);
            }
            if matches!(
                (info.ep_direction, dir),
                (EpDirection::RX, Direction::In) | (EpDirection::TX, Direction::Out)
            ) {
                return Err(DirectionNotSupported);
            }
            if self.config(index, dir).is_some() {
                return Err(EndpointInUse);
            }
            if let Some(other) = self.config(index, opposite) {
                if index != 0 && cfg!(musb_shared_fifo) {
                    return Err(EndpointInUse);
                }
                if !can_pair(ep_type, other.ep_type, allow_fallback) {
                    return Err(EndpointInUse);
                }
            }
            Ok(())
        };

        if let Some(index) = requested {
            check(index, true)?;
            return Ok(index);
        }

        // Prefer a dedicated number for bulk. Only share it or mix non-ISO
        // types when the first pass cannot place the endpoint.
        let find = |allow_fallback| (1..ENDPOINTS.len()).find(|&i| check(i, allow_fallback).is_ok());
        find(false).or_else(|| find(true)).ok_or(EndpointOverflow)
    }
}

fn can_pair(ep_type: EndpointType, other_type: EndpointType, allow_fallback: bool) -> bool {
    let same_non_bulk = ep_type == other_type && ep_type != EndpointType::Bulk;
    let fallback_non_iso = allow_fallback
        && ep_type != EndpointType::Isochronous
        && other_type != EndpointType::Isochronous;
    same_non_bulk || fallback_non_iso
}
