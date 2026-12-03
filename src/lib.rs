#![doc = include_str!("../README.md")]
#![doc(html_no_source)]

pub mod inventory;
#[cfg(feature = "syntax")]
pub mod outline;
pub mod source;
#[cfg(feature = "syntax")]
pub mod syntax;
