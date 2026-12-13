//! Safe lazy property initializers for Boa script contexts.

use boa_engine::property::PropertyDescriptor;
use boa_engine::{Context, JsArgs, JsObject, JsResult, JsValue, NativeFunction, js_string};

#[derive(Clone)]
struct LazyBags {
    globals: JsObject,
    props: JsObject,
}

fn lazy_bags(context: &mut Context) -> LazyBags {
    if let Some(existing) = context.get_data::<LazyBags>() {
        return existing.clone();
    }
    let bags = LazyBags {
        globals: JsObject::with_null_proto(),
        props: JsObject::with_null_proto(),
    };
    context.insert_data(bags.clone());
    bags
}

fn define_lazy(
    target: &JsObject,
    bag: JsObject,
    name: &'static str,
    build: fn(&mut Context) -> JsResult<JsValue>,
    context: &mut Context,
) -> JsResult<()> {
    // Store initialized values in a traceable null-proto JsObject instead of
    // redefining the property descriptor on `target` inside the getter/setter.
    // Redefining inside `__get__`/`__set__` mutates `target`'s shape after
    // Boa records the pre-call slot, poisoning `GetNameGlobal`/`GetPropertyByName`
    // inline caches in loops.
    let getter = NativeFunction::from_copy_closure_with_captures(
        move |_, _, store: &JsObject, ctx| {
            let key = js_string!(name);
            if store.has_own_property(key.clone(), ctx)? {
                return store.get(key, ctx);
            }
            let value = build(ctx)?;
            store.create_data_property_or_throw(key, value.clone(), ctx)?;
            Ok(value)
        },
        bag.clone(),
    )
    .to_js_function(context.realm());

    let setter = NativeFunction::from_copy_closure_with_captures(
        move |_, args, store: &JsObject, ctx| {
            let assigned = args.get_or_undefined(0).clone();
            store.create_data_property_or_throw(js_string!(name), assigned, ctx)?;
            Ok(JsValue::undefined())
        },
        bag,
    )
    .to_js_function(context.realm());

    target.define_property_or_throw(
        js_string!(name),
        PropertyDescriptor::builder()
            .get(getter)
            .set(setter)
            .enumerable(true)
            .configurable(true),
        context,
    )?;
    Ok(())
}

/// Registers an own enumerable, configurable, writable-via-overwrite lazy global on `globalThis`.
pub(crate) fn define_lazy_global(
    name: &'static str,
    build: fn(&mut Context) -> JsResult<JsValue>,
    context: &mut Context,
) -> JsResult<()> {
    let global = context.global_object();
    let bag = lazy_bags(context).globals;
    define_lazy(&global, bag, name, build, context)
}

/// Registers an own enumerable, configurable, writable-via-overwrite lazy property on `target`.
pub(crate) fn define_lazy_property(
    target: &JsObject,
    name: &'static str,
    build: fn(&mut Context) -> JsResult<JsValue>,
    context: &mut Context,
) -> JsResult<()> {
    let bag = lazy_bags(context).props;
    define_lazy(target, bag, name, build, context)
}
