// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S11 stub: builds the HTTP request body for a future result upload.
//! Disabled by default and contains NO network code. Sending anything needs
//! the user's explicit OK first (and would live in a separate crate, so the
//! "no network" gate on this one keeps holding).
//! TODO(user OK): a `lbench-share-net` crate that POSTs [`UploadRequest`] to
//! the user's own site, after the consent prompt and the byte preview.

use crate::share::{self, ShareDoc};

/// Upload is off unless this is flipped by an explicit, per-send user action.
pub const ENABLED_BY_DEFAULT: bool = false;
/// Mirrors the Worker's size cap.
pub const MAX_BODY_BYTES: usize = 64 * 1024;
pub const PATH: &str = "/api/v1/results";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRequest {
    pub path: &'static str,
    pub content_type: &'static str,
    pub body: String,
}

/// Build the request for `doc`; `None` if the body would exceed the cap.
/// The Turnstile token is attached by the browser step, never here.
pub fn build_request(doc: &ShareDoc) -> Option<UploadRequest> {
    let body = share::to_json(doc);
    (body.len() <= MAX_BODY_BYTES).then_some(UploadRequest { path: PATH, content_type: "application/json", body })
}

const _: () = assert!(!ENABLED_BY_DEFAULT);
