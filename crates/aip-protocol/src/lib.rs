//! Shared protocol identity, independent of either the product compiler or the
//! historical PoC Core IR and contract generator.
#![no_std]

/// Version of the wire protocol and the shape of the contract document.
/// The major number is the compatibility boundary. Within one major, the
/// contract document only gains optional keys. See COMPATIBILITY.md.
pub const PROTOCOL_VERSION: &str = "aip-protocol/1.0";
