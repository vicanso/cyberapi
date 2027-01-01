//! CyberAPI's domain (L0 in `docs/architecture.md`): the data model and the
//! pure rules over it. No I/O, no clock, no gpui — everything here is plain
//! data in and plain data out, so it is the same on the desktop, in the
//! browser and on the bridge, and it is tested without any of them.

#![forbid(unsafe_code)]

#[cfg(feature = "full")]
pub mod access;
#[cfg(feature = "full")]
pub mod ai_actions;
#[cfg(feature = "full")]
pub mod ai_stream;
#[cfg(feature = "full")]
pub mod assertions;
#[cfg(feature = "full")]
pub mod auth;
#[cfg(feature = "full")]
pub mod aws_sigv4;
#[cfg(feature = "full")]
pub mod backup;
#[cfg(feature = "full")]
pub mod certificates;
#[cfg(feature = "full")]
pub mod code;
#[cfg(feature = "full")]
pub mod collection;
pub mod comments;
#[cfg(feature = "full")]
pub mod cookie;
#[cfg(feature = "full")]
pub mod curl;
#[cfg(feature = "full")]
pub mod diff;
#[cfg(feature = "full")]
pub mod digest;
#[cfg(feature = "full")]
pub mod dir_format;
#[cfg(feature = "full")]
pub mod directory;
#[cfg(feature = "full")]
pub(crate) mod doc_templates;
#[cfg(feature = "full")]
mod docs_models;
#[cfg(feature = "full")]
pub mod environments;
#[cfg(feature = "full")]
pub mod export;
pub(crate) mod faker;
#[cfg(feature = "full")]
pub mod find_replace;
pub mod format;
pub mod graphql;
#[cfg(feature = "full")]
pub mod graphql_format;
#[cfg(feature = "full")]
pub mod graphql_schema;
#[cfg(feature = "full")]
pub mod graphql_sdl;
#[cfg(feature = "full")]
pub mod graphql_ws;
#[cfg(feature = "full")]
pub mod grpc;
#[cfg(feature = "full")]
pub mod host_map;
#[cfg(feature = "full")]
pub mod html_docs;
mod id;
#[cfg(feature = "full")]
pub mod import;
#[cfg(feature = "full")]
pub mod inherit;
#[cfg(feature = "full")]
pub mod json_body_format;
#[cfg(feature = "full")]
pub mod json_filter;
#[cfg(feature = "full")]
mod json_pretty;
#[cfg(feature = "full")]
pub mod json_view;
#[cfg(feature = "full")]
pub mod jwt_bearer;
#[cfg(feature = "full")]
pub mod load;
#[cfg(feature = "full")]
pub mod load_report;
#[cfg(feature = "full")]
pub mod local_only;
#[cfg(feature = "full")]
pub mod markdown_docs;
#[cfg(feature = "full")]
pub mod mcp;
#[cfg(feature = "full")]
pub mod media;
#[cfg(feature = "full")]
pub mod merge;
#[cfg(feature = "full")]
pub mod mock;
#[cfg(feature = "full")]
pub mod model;
#[cfg(not(feature = "full"))]
pub mod model {
    pub use crate::model_basic::*;
}
mod model_basic;
#[cfg(feature = "full")]
pub mod monitor;
#[cfg(feature = "full")]
pub mod oauth;
#[cfg(feature = "full")]
pub mod prefs;
pub mod presence;
#[cfg(feature = "full")]
pub mod proxy;
#[cfg(feature = "full")]
pub mod redirect;
#[cfg(feature = "full")]
pub mod response;
#[cfg(feature = "full")]
mod response_summary;
#[cfg(feature = "full")]
pub mod reviews;
#[cfg(feature = "full")]
pub mod run;
#[cfg(feature = "full")]
pub mod run_plan;
#[cfg(feature = "full")]
pub mod run_record;
#[cfg(feature = "full")]
mod schema_cache;
#[cfg(feature = "full")]
pub mod schema_docs;
#[cfg(feature = "full")]
pub mod schemas;
pub mod script;
#[cfg(feature = "full")]
pub mod search;
pub mod secrets;
#[cfg(feature = "full")]
pub mod self_check;
#[cfg(feature = "full")]
pub mod send;
#[cfg(feature = "full")]
mod send_prepare;
#[cfg(not(feature = "full"))]
pub mod send {
    pub use crate::send_lite::{
        base64_bytes, encode_uri_bytes, encode_uri_component, form_fields, strip_json_comments,
    };
}
mod send_lite;
#[cfg(feature = "full")]
mod send_vars;
#[cfg(feature = "full")]
pub mod shared_script;
#[cfg(feature = "full")]
pub mod sse;
#[cfg(feature = "full")]
pub mod sync;
#[cfg(feature = "full")]
pub mod tab_order;
pub mod template;
#[cfg(feature = "full")]
pub mod template_hints;
mod time;
#[cfg(feature = "full")]
pub mod transfer;
#[cfg(feature = "full")]
pub mod tree;
#[cfg(feature = "full")]
pub mod undo;
#[cfg(feature = "full")]
pub mod update;
pub mod version;
#[cfg(feature = "full")]
pub mod versions;
#[cfg(feature = "full")]
pub mod ws;

pub use id::{AccountId, CollectionId, EnvironmentId, InviteId, ItemId, McpTokenId, TeamId, VariableId};
pub use time::Timestamp;
