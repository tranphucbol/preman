//! Dioxus's hooks behind one compiled copy each. Dioxus compiles the whole of a hook again for
//! every closure it is given, which was 200 KB of the page; a boxed closure makes it one.
//! `clippy.toml` keeps the page off Dioxus's own.

#![allow(clippy::disallowed_methods)]

use std::future::Future;
use std::pin::Pin;

use dioxus::prelude::{Effect, UseFuture};

type Task = Pin<Box<dyn Future<Output = ()>>>;

#[track_caller]
pub fn use_effect(callback: impl FnMut() + 'static) -> Effect {
    boxed_effect(Box::new(callback))
}

#[track_caller]
#[inline(never)]
fn boxed_effect(callback: Box<dyn FnMut()>) -> Effect {
    dioxus::prelude::use_effect(callback)
}

pub fn use_future<F: Future<Output = ()> + 'static>(mut future: impl FnMut() -> F + 'static) -> UseFuture {
    boxed_future(Box::new(move || Box::pin(future())))
}

#[inline(never)]
fn boxed_future(future: Box<dyn FnMut() -> Task>) -> UseFuture {
    dioxus::prelude::use_future(future)
}
