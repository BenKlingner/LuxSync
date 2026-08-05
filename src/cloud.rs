//! Cloud sync feature stub for the open-source build.
//!
//! Enabling `--features cloud` documents the Cargo seam used by LuxSync Cloud
//! product builds. This repository does **not** contain proprietary hosted-sync,
//! auth, or billing code. Real cloud support lives in the private `luxsync-cloud`
//! project, which registers a [`crate::sync_store::CloudBackend`] at startup
//! instead of relying on this stub.
//!
//! Building the public crate with `cloud` enabled fails closed so OSS releases
//! cannot accidentally claim cloud support.

#![cfg(feature = "cloud")]

compile_error!(
    "The `cloud` Cargo feature is a documented seam only. \
     Proprietary LuxSync Cloud code is not shipped in this repository. \
     Build the Pro binary from the private luxsync-cloud project, which \
     depends on this crate without enabling `cloud` and registers a CloudBackend."
);
