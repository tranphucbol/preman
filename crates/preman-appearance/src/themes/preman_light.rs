//! preman's own light theme, by hand like `preman_dark.rs` and its partner: the same hues in the
//! same roles, each set at the lightness a light surface needs.

use std::borrow::Cow::Borrowed as B;

use crate::theme::{Theme, Variant};

pub static PREMAN_LIGHT: Theme = Theme {
    id: B("preman-light"),
    name: B("preman Light"),
    variant: Variant::Light,
    source: B("preman"),
    licence: B("MIT"),
    colors: [
        B("#fbfcff"), // canvas
        B("#f4f6fc"), // panel
        B("#eceff8"), // control
        B("#e3e7f3"), // hover
        B("#dde5fc"), // selected
        B("#d6dbe6"), // line
        B("#b6bdd0"), // line-strong
        B("#1a2135"), // ink
        B("#40475b"), // ink-dim
        B("#5c6479"), // ink-faint
        B("#727a90"), // glyph
        B("#3851d2"), // accent
        B("#03754d"), // ok
        B("#835c00"), // warn
        B("#cb0e3c"), // danger
        B("#03754d"), // method-get
        B("#835c00"), // method-post
        B("#1a66b9"), // method-put
        B("#7546dc"), // method-patch
        B("#cb0e3c"), // method-delete
        B("#025f74"), // method-grpc
    ],
    verbs: [
        B("#963000"), // method-kafka
        B("#375900"), // method-sql
        B("#b0218f"), // method-redis
        B("#0a4a45"), // method-websocket
    ],
    brands: [
        B("#4479a1"), // brand-mysql
        B("#003545"), // brand-mariadb
        B("#dc150b"), // brand-tidb
        B("#4169e1"), // brand-postgres
        B("#003b57"), // brand-sqlite
    ],
    syntax: [
        B("#5c6479"), // comment
        B("#4e566b"), // comment-doc
        B("#7546dc"), // keyword
        B("#cb0e3c"), // keyword-import
        B("#025f74"), // storage-modifier
        B("#835c00"), // atom
        B("#835c00"), // number
        B("#03754d"), // string
        B("#025f74"), // string-escape
        B("#1c6a4c"), // regex
        B("#b03048"), // operator
        B("#5c6479"), // punctuation
        B("#40475b"), // bracket
        B("#1a2135"), // variable
        B("#6a4aa8"), // parameter
        B("#3851d2"), // property
        B("#025f74"), // constant
        B("#1a66b9"), // function
        B("#03754d"), // method
        B("#835c00"), // type
        B("#835c00"), // class-name
        B("#025f74"), // namespace
        B("#7546dc"), // decorator
        B("#cb0e3c"), // label
        B("#025f74"), // macro
        B("#cb0e3c"), // tag-name
        B("#835c00"), // attribute-name
        B("#03754d"), // attribute-value
        B("#025f74"), // url
        B("#cb0e3c"), // invalid
        B("#03754d"), // diff-added
        B("#835c00"), // diff-modified
        B("#cb0e3c"), // diff-removed
        B("#3851d2"), // heading
        B("#025f74"), // link
        B("#bf1a78"), // template
    ],
    shadow_float: B("0 4px 12px rgb(75 76 77 / 0.16)"),
    flow: [
        B("#ecedf0"),              // flow-ground
        B("#cdd1dc"),              // flow-dot
        B("#d8691d"),              // flow-data
        B("#818694"),              // flow-handle
        B("#fdfeff"),              // node
        B("#f0f1f2"),              // node-head
        B("#e6e6e7"),              // node-head-hover
        B("#ffffff"),              // node-well
        B("#c6ccdb"),              // node-border
        B("rgb(16 24 40 / 0.05)"), // node-halo
        B("#8e94a2"),              // wire
    ],
    shadow_node: B("0 1px 2px rgb(16 24 40 / 0.10), 0 6px 18px rgb(16 24 40 / 0.09)"),
    shadow_node_lift: B("0 2px 4px rgb(16 24 40 / 0.12), 0 16px 40px rgb(16 24 40 / 0.16)"),
};
