//! `adr` — the adr module's logic service.
//!
//! **It holds no store, and that absence is the design (D4).** There is no sqlx
//! and no `yadgar-store` in this crate's dependency tree: a logic service reaches
//! its data only over the `-db` API, which is what makes the twin a connection
//! concentrator rather than merely a boundary. N replicas of this service with
//! embedded pools would multiply connections against an engine with hard limits.

#![forbid(unsafe_code)]

pub mod rotate;
pub mod rules;
pub mod serve;
pub mod service;
pub mod upstream;

/// Generated from the vendored contract (D16, D70). The module tree mirrors the
/// protobuf package path — generated cross-package references are emitted as
/// `super::super::common::v1::Meta`, so a flattened tree fails to compile.
///
/// `doc_lazy_continuation` is allowed because prost copies proto comments into
/// doc comments verbatim, and the v22 contract's wrapped list items fail that
/// lint in code this crate does not write (yaadgaar 1561).
#[allow(clippy::doc_lazy_continuation)]
pub mod pb {
    pub mod yadgar {
        pub mod common {
            pub mod v1 {
                tonic::include_proto!("yadgar.common.v1");
            }
        }
        pub mod adr {
            pub mod v1 {
                tonic::include_proto!("yadgar.adr.v1");
            }
        }
        pub mod adrapi {
            pub mod v1 {
                tonic::include_proto!("yadgar.adrapi.v1");
            }
        }
    }
}
