//! Standard Web/sandbox globals: `console`, `atob`/`btoa`, `CryptoJS`,
//! `require('crypto-js')`, `URL`/`URLSearchParams`, 8 MiB `ArrayBuffer` cap,
//! and explicit traps for forbidden network/navigation APIs.

use crate::crypto_js::build_crypto_js;
use crate::lazy::define_lazy_global;
use crate::state::{SharedState, arg_str, forbidden, format_js_value, throw_type};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cyberapi_core::script::ScriptLogLevel;
use rquickjs::function::{Opt, Rest};
use rquickjs::{Ctx, Function, Object, Result, Value};

/// Maximum single `ArrayBuffer` / `TypedArray` backing allocation allowed (8 MiB).
pub(crate) const MAX_BUFFER_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn install<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<()> {
    let console_state = state.clone();
    define_lazy_global(ctx, "console", move |c| build_console(c, &console_state))?;

    let globals = ctx.globals();
    globals.set("atob", Function::new(ctx.clone(), js_atob)?.with_length(1)?)?;
    globals.set("btoa", Function::new(ctx.clone(), js_btoa)?.with_length(1)?)?;

    define_lazy_global(ctx, "CryptoJS", |c| build_crypto_js(c).map(Object::into_value))?;
    globals.set("require", Function::new(ctx.clone(), js_require)?.with_length(1)?)?;

    crate::url_globals::install(ctx, state)?;
    install_buffer_limits(ctx)?;
    install_forbidden_traps(ctx)
}

fn build_console<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Value<'js>> {
    let console = Object::new(ctx.clone())?;
    for (name, level) in [
        ("log", ScriptLogLevel::Log),
        ("info", ScriptLogLevel::Info),
        ("warn", ScriptLogLevel::Warn),
        ("error", ScriptLogLevel::Error),
        ("debug", ScriptLogLevel::Debug),
    ] {
        let st = state.clone();
        let f = Function::new(ctx.clone(), move |c: Ctx<'js>, args: Rest<Value<'js>>| {
            let parts: Vec<String> = args.0.iter().map(|arg| format_js_value(&c, arg, 0, false)).collect();
            st.borrow_mut().push_log(level, parts.join(" "));
            Ok::<_, rquickjs::Error>(())
        })?
        .with_length(0)?;
        console.set(name, f)?;
    }
    Ok(console.into_value())
}

fn js_btoa<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let text = arg_str(&ctx, &val)?;
    let mut bytes = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let code = ch as u32;
        if code > 0xff {
            return Err(throw_type(
                &ctx,
                "btoa failed: string contains characters outside Latin1 range",
            ));
        }
        bytes.push(code as u8);
    }
    let encoded = STANDARD.encode(bytes);
    rquickjs::String::from_str(ctx, &encoded).map(rquickjs::String::into_value)
}

fn js_atob<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let text = arg_str(&ctx, &val)?;
    let cleaned: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|err| throw_type(&ctx, &format!("atob failed: {err}")))?;
    let out: String = bytes.into_iter().map(char::from).collect();
    rquickjs::String::from_str(ctx, &out).map(rquickjs::String::into_value)
}

fn js_require<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(&ctx, &val)?;
    if name == "crypto-js" {
        return ctx.globals().get("CryptoJS");
    }
    Err(forbidden(
        &ctx,
        format!("require('{name}') is not supported; built-in CryptoJS, URL, and atob/btoa are already available"),
    ))
}

fn install_buffer_limits<'js>(ctx: &Ctx<'js>) -> Result<()> {
    let script = format!(
        r#"(function() {{
            const MAX_BYTES = {MAX_BUFFER_BYTES};
            function checkBytes(n) {{
                const num = Number(n);
                if (num > MAX_BYTES) {{
                    throw new RangeError("ArrayBuffer byte length exceeds maximum buffer size (8 MiB)");
                }}
            }}
            function wrapBufferCtor(name) {{
                const Orig = globalThis[name];
                if (typeof Orig !== "function") return;
                const Wrapped = new Proxy(Orig, {{
                    construct(target, args, newTarget) {{
                        checkBytes(args[0]);
                        if (args[1] && typeof args[1] === "object" && args[1].maxByteLength !== undefined) {{
                            checkBytes(args[1].maxByteLength);
                        }}
                        return Reflect.construct(target, args, newTarget === Wrapped ? target : newTarget);
                    }},
                    apply(target, thisArg, args) {{
                        return Reflect.apply(target, thisArg, args);
                    }}
                }});
                if (Orig.prototype) {{
                    Object.defineProperty(Orig.prototype, "constructor", {{
                        value: Wrapped,
                        writable: true,
                        enumerable: false,
                        configurable: true
                    }});
                }}
                globalThis[name] = Wrapped;
                return Orig;
            }}
            const OrigAB = wrapBufferCtor("ArrayBuffer");
            const OrigSAB = wrapBufferCtor("SharedArrayBuffer");
            if (OrigAB && OrigAB.prototype) {{
                for (const method of ["resize", "transfer", "transferToFixedLength"]) {{
                    const orig = OrigAB.prototype[method];
                    if (typeof orig === "function") {{
                        Object.defineProperty(OrigAB.prototype, method, {{
                            value: function(newLen) {{
                                if (newLen !== undefined) checkBytes(newLen);
                                return orig.apply(this, arguments);
                            }},
                            writable: true,
                            enumerable: false,
                            configurable: true
                        }});
                    }}
                }}
            }}
            for (const name of [
                "Int8Array", "Uint8Array", "Uint8ClampedArray",
                "Int16Array", "Uint16Array", "Int32Array", "Uint32Array",
                "Float32Array", "Float64Array", "BigInt64Array", "BigUint64Array",
                "Float16Array"
            ]) {{
                const Orig = globalThis[name];
                if (typeof Orig !== "function") continue;
                const bpe = Orig.BYTES_PER_ELEMENT || 1;
                const Wrapped = new Proxy(Orig, {{
                    construct(target, args, newTarget) {{
                        const first = args[0];
                        if (typeof first === "number") {{
                            checkBytes(first * bpe);
                        }} else if (
                            first &&
                            typeof first === "object" &&
                            !(OrigAB && first instanceof OrigAB) &&
                            !(OrigSAB && first instanceof OrigSAB) &&
                            typeof first.length === "number"
                        ) {{
                            checkBytes(first.length * bpe);
                        }}
                        return Reflect.construct(target, args, newTarget === Wrapped ? target : newTarget);
                    }}
                }});
                if (Orig.prototype) {{
                    Object.defineProperty(Orig.prototype, "constructor", {{
                        value: Wrapped,
                        writable: true,
                        enumerable: false,
                        configurable: true
                    }});
                }}
                globalThis[name] = Wrapped;
            }}
        }})();"#
    );
    ctx.eval::<(), _>(script)
}

fn install_forbidden_traps<'js>(ctx: &Ctx<'js>) -> Result<()> {
    let globals = ctx.globals();
    let trap_fn = Function::new(ctx.clone(), trap_network)?;
    globals.set("fetch", trap_fn.clone())?;
    // `Function::new` produces a non-constructible function in QuickJS; wrap XHR/WebSocket
    // in JS `function` closures so both `new XMLHttpRequest()` and `XMLHttpRequest()`
    // report `ForbiddenApi` instead of `TypeError: not a constructor`.
    let make_ctor: Function = ctx.eval("(function(trap) { return function() { return trap(); }; })")?;
    for name in ["XMLHttpRequest", "WebSocket"] {
        let ctor: Function = make_ctor.call((trap_fn.clone(),))?;
        globals.set(name, ctor)?;
    }
    define_lazy_global(ctx, "postman", build_postman)
}

fn build_postman<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    let postman = Object::new(ctx.clone())?;
    postman.set(
        "setNextRequest",
        Function::new(ctx.clone(), trap_set_next_request)?.with_length(1)?,
    )?;
    Ok(postman.into_value())
}

fn trap_network<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    Err(forbidden(
        &ctx,
        "network APIs (fetch / XMLHttpRequest / WebSocket) are disabled in CyberAPI's pure-computation sandbox",
    ))
}

pub(crate) fn trap_set_next_request<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    Err(forbidden(
        &ctx,
        "setNextRequest is not supported; use a saved RunPlan (运行方案) for custom step ordering and skip conditions",
    ))
}
