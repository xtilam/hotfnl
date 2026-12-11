//! Internal helper macros.
//!
//! `make_fn!` generates blanket trait implementations for callback types.

macro_rules! make_fn {
  ($name: ident : $($fn:tt)*) => {
    pub trait $name: $($fn)* + Send + Sync + 'static {}
    impl<T> $name for T where T: $($fn)* + Send + Sync + 'static {}
  };
}
pub(crate) use make_fn;
