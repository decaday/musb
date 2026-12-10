#![allow(non_snake_case)]
#![allow(unused)]
#![allow(non_camel_case_types)]
#![allow(clippy::missing_safety_doc)]
#![allow(clippy::identity_op)]
#![allow(clippy::unnecessary_cast)]
#![allow(clippy::erasing_op)]

pub use crate::common;

pub mod regs {
    include!(concat!("pac/", env!("MUSB_PROFILE"), "/regs.rs"));
}

include!(concat!("pac/", env!("MUSB_PROFILE"), "/info.rs"));
