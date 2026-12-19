//! Safe lazy property initializers for QuickJS script contexts.

use rquickjs::function::{Opt, This};
use rquickjs::object::{Accessor, Property};
use rquickjs::{Atom, Ctx, Filter, Object, Result, Value};

/// Registers an own enumerable, configurable, writable-via-overwrite lazy property on `target`.
pub(crate) fn define_lazy_property<'js, F>(target: &Object<'js>, name: &'static str, build: F) -> Result<()>
where
    F: Fn(&Ctx<'js>) -> Result<Value<'js>> + 'js,
{
    let getter = move |ctx: Ctx<'js>, this: This<Value<'js>>| -> Result<Value<'js>> {
        let val = build(&ctx)?;
        if let Some(obj) = this.0.as_object() {
            let is_own = obj.own_keys::<Atom<'js>>(Filter::new().string()).any(|res| {
                res.ok()
                    .and_then(|atom| atom.to_string().ok())
                    .is_some_and(|k| k == name)
            });
            if is_own {
                let _ = obj.prop(name, Property::from(val.clone()).writable().enumerable().configurable());
            }
        }
        Ok(val)
    };
    let setter = move |ctx: Ctx<'js>, this: This<Value<'js>>, val: Opt<Value<'js>>| -> Result<()> {
        if let Some(obj) = this.0.as_object() {
            let assigned = val.0.unwrap_or_else(|| Value::new_undefined(ctx));
            obj.prop(name, Property::from(assigned).writable().enumerable().configurable())?;
        }
        Ok(())
    };

    target.prop(name, Accessor::from(getter).set(setter).enumerable().configurable())
}

/// Registers an own enumerable, configurable, writable-via-overwrite lazy global on `globalThis`.
pub(crate) fn define_lazy_global<'js, F>(ctx: &Ctx<'js>, name: &'static str, build: F) -> Result<()>
where
    F: Fn(&Ctx<'js>) -> Result<Value<'js>> + 'js,
{
    let global = ctx.globals();
    define_lazy_property(&global, name, build)
}
