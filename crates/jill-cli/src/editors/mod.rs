//! Editor / data-tool subcommand implementations behind the `editors` feature.
//!
//! Each module backs one `jill <format> <action>` subcommand, porting the
//! former standalone `tools/jill-*` binaries onto `jill-data` parsers
//! and `jill-export` converters.

pub mod cfg;
pub mod jn;
pub mod sha;
pub mod vcl;
