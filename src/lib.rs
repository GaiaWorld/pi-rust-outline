#![doc = include_str!("../README.md")]
#![doc(html_no_source)]

#[cfg(feature = "cargo")]
pub mod cargo;
#[cfg(feature = "syntax")]
pub mod comments;
#[cfg(feature = "syntax")]
pub mod dependencies;
#[cfg(feature = "syntax")]
pub mod diagram;
#[cfg(feature = "syntax")]
pub mod diff;
#[cfg(feature = "syntax")]
pub mod directory;
pub mod inventory;
#[cfg(feature = "syntax")]
pub mod module_tree;
#[cfg(feature = "syntax")]
pub mod outline;
#[cfg(feature = "syntax")]
pub mod serialization;
pub mod source;
pub mod submission;
#[cfg(feature = "syntax")]
pub mod syntax;
#[cfg(feature = "syntax")]
pub mod views;
