use std::sync::{Arc, RwLock};

use crate::{HotLib, hotreload::macro_utils::make_fn};
make_fn!(OnHotLibEvent: Fn(HotLibEvents));

#[derive(Default)]
pub struct HotLibEvent {
  events: Vec<Arc<dyn OnHotLibEvent>>,
}

impl HotLibEvent {
  pub fn push(&mut self, callback: impl OnHotLibEvent) -> usize {
    let callback: Arc<dyn OnHotLibEvent> = Arc::new(callback);
    let ptr = Arc::as_ptr(&callback) as *const () as usize;
    self.events.push(callback);
    ptr
  }
  pub fn remove(&mut self, ptr: usize) {
    self
      .events
      .retain(|cb| Arc::as_ptr(cb) as *const () as usize != ptr);
  }
  pub fn global(callback: impl OnHotLibEvent) {
    HotLib::get_instance().event.write().unwrap().push(callback);
  }
  pub fn local(callback: impl OnHotLibEvent) -> HotLibEventLocal {
    HotLibEventLocal::new(callback)
  }
}

/// Runs the registered callbacks for `event_type`.
///
/// The registry lock is released before any callback runs: callbacks execute on the
/// smol worker threads and may register or drop a [`HotLibEventLocal`], which needs the
/// write lock.
pub fn trigger(events: &Arc<RwLock<HotLibEvent>>, event_type: HotLibEvents) {
  let callbacks: Vec<Arc<dyn OnHotLibEvent>> = {
    let events = events.read().unwrap();
    events.events.clone()
  };
  for callback in callbacks {
    callback(event_type.clone());
  }
}

#[derive(Debug)]
pub struct HotLibEventLocal(usize);

impl HotLibEventLocal {
  pub fn new(callback: impl OnHotLibEvent) -> Self {
    Self(
      HotLib::get_instance()
        .event
        .clone()
        .write()
        .unwrap()
        .push(callback),
    )
  }
}
impl Drop for HotLibEventLocal {
  fn drop(&mut self) {
    HotLib::get_instance()
      .event
      .clone()
      .write()
      .unwrap()
      .remove(self.0);
  }
}
#[derive(Debug, Clone)]
pub enum HotLibEvents {
  SourceChanged,
  StartRebuild,
  PatchSuccess,
  PatchError,
  CleanUp,
  BuildSuccess,
  BuildFailed,
}

#[allow(clippy::derivable_impls)]
impl Default for HotLibEvents {
  fn default() -> Self {
    HotLibEvents::PatchSuccess
  }
}

// use crate::{HotLib, PatchErr, hotreload::macro_utils::make_fn};
// use std::{
//   collections::BTreeSet,
//   sync::{Arc, RwLock},
// };
//
// macro_rules! make_hot_lib {
//   ($name: ident {$($field: ident: $type: tt,)*}) => {
//     /// A scoped listener over a set of lifecycle callbacks.
//     ///
//     /// Holds the set of registered callback pointers and unregisters them when dropped.
//     pub struct EventCallbackList {
//       /// The shared event registry this listener is bound to.
//       pub event: Arc<RwLock<$name>>,
//       $(pub $field: BTreeSet<usize>,)*
//     }
//     impl Drop for EventCallbackList {
//       fn drop(&mut self) {
//         let mut event = self.event.write().unwrap();
//         $({
//           event.$field.retain(|fn_ptr| {
//             let ptr = fn_ptr as *const _ as usize;
//             !self.$field.contains(&ptr)
//           });
//         })*
//       }
//     }
//     impl Default for EventCallbackList {
//       fn default() -> Self {
//         Self {
//           event: HotLib::get_instance().event.clone(),
//           $($field: BTreeSet::new(),)*
//         }
//       }
//     }
//     impl EventCallbackList {
//       $(pub fn $field(&mut self, callback: impl $type) -> &mut Self {
//         self.event.write().unwrap().$field(callback);
//         let (ptr, _) = self.event.write().unwrap().last_callback.take().unwrap();
//         self.$field.insert(ptr);
//         self
//       })*
//     }
//     #[derive(Debug, Clone, Copy, PartialEq, Eq)]
//     /// Identifies the kind of a lifecycle callback for bookkeeping.
//     #[allow(clippy::enum_variant_names)]
//     pub enum CallbackType {
//       $($type,)*
//     }
//
//     /// The shared registry of lifecycle callbacks.
//     #[derive(Default)]
//     pub struct $name {
//       pub last_callback: Option<(usize, CallbackType)>,
//       $(pub $field: Vec<Box<dyn $type>>,)*
//     }
//     impl $name {
//       $(pub fn $field(&mut self, callback: impl $type) -> &mut Self {
//         self.$field.push(Box::new(callback));
//         self.last_callback = Some((self.$field.last().unwrap() as *const _ as usize, CallbackType::$type));
//         self
//       })*
//       pub fn store_callback(&mut self, list: &mut EventCallbackList) -> &mut Self {
//         self.last_callback.take().map(|(ptr, cb_type)| {
//           match cb_type {
//             $(CallbackType::$type => {
//               list.$field.insert(ptr);
//             })*
//           }
//         });
//         self
//       }
//     }
//   };
// }
//
// make_fn!(FnOnPreRebuild: Fn());
// make_fn!(FnOnRebuildSuccess: Fn());
// make_fn!(FnOnRebuildError: Fn());
// make_fn!(FnOnPrePatch: Fn());
// make_fn!(FnOnCleanUp: Fn());
// make_fn!(FnOnPatchSuccess: Fn());
// make_fn!(FnOnPatchError: Fn(PatchErr));
//
// make_hot_lib!(HotLibEvent {
//   on_source_changed: FnOnSourceChanged,
//   on_pre_patch: FnOnPrePatch,
//   on_patch_success: FnOnPatchSuccess,
//   on_patch_error: FnOnPatchError,
//   on_clean_up: FnOnCleanUp,
//   on_pre_rebuild: FnOnPreRebuild,
//   on_rebuild_success: FnOnRebuildSuccess,
//   on_rebuild_error: FnOnRebuildError,
// });

// impl HotLibEvent {
//   /// Runs `callback` immediately, then registers it as an `on_patch_success` callback.
//   pub fn on_boot(&mut self, callback: impl FnOnPatchSuccess) -> &mut Self {
//     callback();
//     self.on_patch_success(callback)
//   }
// }
//
// impl EventCallbackList {
//   /// Runs `callback` immediately, then registers it as an `on_patch_success` callback.
//   pub fn on_boot(&mut self, callback: impl FnOnPatchSuccess) -> &mut Self {
//     callback();
//     self.on_patch_success(callback)
//   }
// }
