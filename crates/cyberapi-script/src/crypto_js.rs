//! `CryptoJS` compatibility shim backed by workspace Rust hash/HMAC crates.

use crate::state::{arg_str, throw_error, throw_syntax, throw_type};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{KeyInit as _, Mac as _};
use md5::Digest as _;
use rquickjs::convert::Coerced;
use rquickjs::function::{Opt, This};
use rquickjs::object::Property;
use rquickjs::{Array, Atom, Ctx, Filter, FromJs, Function, Object, Result, Value};

pub(crate) fn build_crypto_js<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let enc = build_enc(ctx)?;
    let word_array_ns = Object::new(ctx.clone())?;
    word_array_ns.set("create", Function::new(ctx.clone(), word_array_create)?.with_length(2)?)?;

    let lib = Object::new(ctx.clone())?;
    lib.set("WordArray", word_array_ns)?;

    let crypto = Object::new(ctx.clone())?;
    crypto.set("enc", enc)?;
    crypto.set("lib", lib)?;
    crypto.set("MD5", Function::new(ctx.clone(), digest_md5)?.with_length(1)?)?;
    crypto.set("SHA1", Function::new(ctx.clone(), digest_sha1)?.with_length(1)?)?;
    crypto.set("SHA256", Function::new(ctx.clone(), digest_sha256)?.with_length(1)?)?;
    crypto.set("SHA512", Function::new(ctx.clone(), digest_sha512)?.with_length(1)?)?;
    crypto.set("HmacMD5", Function::new(ctx.clone(), hmac_md5)?.with_length(2)?)?;
    crypto.set("HmacSHA1", Function::new(ctx.clone(), hmac_sha1)?.with_length(2)?)?;
    crypto.set("HmacSHA256", Function::new(ctx.clone(), hmac_sha256)?.with_length(2)?)?;
    crypto.set("HmacSHA512", Function::new(ctx.clone(), hmac_sha512)?.with_length(2)?)?;
    Ok(crypto)
}

fn build_enc<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let enc = Object::new(ctx.clone())?;
    enc.set("Hex", make_encoder(ctx, "Hex", enc_hex_stringify, enc_hex_parse)?)?;
    enc.set("Base64", make_encoder(ctx, "Base64", enc_b64_stringify, enc_b64_parse)?)?;
    enc.set(
        "Base64url",
        make_encoder(ctx, "Base64url", enc_b64u_stringify, enc_b64u_parse)?,
    )?;
    enc.set("Utf8", make_encoder(ctx, "Utf8", enc_utf8_stringify, enc_utf8_parse)?)?;
    enc.set(
        "Latin1",
        make_encoder(ctx, "Latin1", enc_latin1_stringify, enc_latin1_parse)?,
    )?;
    Ok(enc)
}

fn make_encoder<'js>(
    ctx: &Ctx<'js>,
    kind: &str,
    stringify: fn(Ctx<'js>, Opt<Value<'js>>) -> Result<Value<'js>>,
    parse: fn(Ctx<'js>, Opt<Value<'js>>) -> Result<Value<'js>>,
) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.prop("__cyberapiEnc", Property::from(kind))?;
    obj.set("stringify", Function::new(ctx.clone(), stringify)?.with_length(1)?)?;
    obj.set("parse", Function::new(ctx.clone(), parse)?.with_length(1)?)?;
    Ok(obj)
}

fn new_word_array<'js>(ctx: &Ctx<'js>, bytes: &[u8]) -> Result<Object<'js>> {
    let words_arr = Array::new(ctx.clone())?;
    for (idx, chunk) in bytes.chunks(4).enumerate() {
        let mut buf = [0u8; 4];
        buf[..chunk.len()].copy_from_slice(chunk);
        words_arr.set(idx, i32::from_be_bytes(buf))?;
    }
    let sig_bytes = i32::try_from(bytes.len()).unwrap_or(i32::MAX);

    let obj = Object::new(ctx.clone())?;
    obj.set("words", words_arr)?;
    obj.set("sigBytes", sig_bytes)?;
    obj.prop("__cyberapiWordArray", Property::from(true))?;
    obj.set("toString", Function::new(ctx.clone(), wa_to_string)?.with_length(1)?)?;
    obj.set("concat", Function::new(ctx.clone(), wa_concat)?.with_length(1)?)?;
    obj.set("clone", Function::new(ctx.clone(), wa_clone)?.with_length(0)?)?;
    Ok(obj)
}

fn has_own_prop<'js>(obj: &Object<'js>, target: &str) -> bool {
    obj.own_keys::<Atom<'js>>(Filter::new().string()).any(|res| {
        res.ok()
            .and_then(|atom| atom.to_string().ok())
            .is_some_and(|name| name == target)
    })
}

fn is_word_array<'js>(val: &Value<'js>) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    if obj.get::<_, Option<bool>>("__cyberapiWordArray").ok().flatten() == Some(true) {
        return true;
    }
    has_own_prop(obj, "words") && has_own_prop(obj, "sigBytes")
}

fn word_array_bytes<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Vec<u8>> {
    let Some(obj) = val.as_object() else {
        return Err(throw_type(ctx, "expected a CryptoJS WordArray"));
    };
    let words_val: Value<'js> = obj.get("words")?;
    let words_obj = words_val
        .as_object()
        .ok_or_else(|| throw_type(ctx, "WordArray.words must be an Array"))?;
    let sig_bytes_val: Value<'js> = obj.get("sigBytes")?;
    let len = crate::state::array_len(words_obj);
    let sig_bytes = if let Some(n) = sig_bytes_val.as_number() {
        usize::try_from(n as i64).unwrap_or(0)
    } else {
        len.saturating_mul(4)
    };
    let mut out = Vec::with_capacity(sig_bytes);
    for idx in 0..len {
        if out.len() >= sig_bytes {
            break;
        }
        let elem: Value<'js> = words_obj.get(u32::try_from(idx).unwrap_or(u32::MAX))?;
        let word = Coerced::<i32>::from_js(ctx, elem)?.0;
        out.extend_from_slice(&word.to_be_bytes());
    }
    out.truncate(sig_bytes);
    Ok(out)
}

fn input_to_bytes<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Vec<u8>> {
    if is_word_array(val) {
        word_array_bytes(ctx, val)
    } else {
        Ok(arg_str(ctx, val)?.into_bytes())
    }
}

fn word_array_create<'js>(ctx: Ctx<'js>, first: Opt<Value<'js>>, second: Opt<Value<'js>>) -> Result<Value<'js>> {
    let first = first.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    if first.is_undefined() || first.is_null() {
        return Ok(new_word_array(&ctx, &[])?.into_value());
    }
    let obj = first
        .as_object()
        .ok_or_else(|| throw_type(&ctx, "WordArray.create expects an array of words"))?;
    let len = crate::state::array_len(obj);
    let mut raw = Vec::with_capacity(len.saturating_mul(4));
    for idx in 0..len {
        let elem: Value<'js> = obj.get(u32::try_from(idx).unwrap_or(u32::MAX))?;
        let w = Coerced::<i32>::from_js(&ctx, elem)?.0;
        raw.extend_from_slice(&w.to_be_bytes());
    }
    let sig_bytes = if let Some(sb) = second.0.and_then(|v| v.as_number()) {
        usize::try_from(sb as i64).unwrap_or(raw.len()).min(raw.len())
    } else {
        raw.len()
    };
    Ok(new_word_array(&ctx, &raw[..sig_bytes])?.into_value())
}

fn wa_to_string<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, enc: Opt<Value<'js>>) -> Result<Value<'js>> {
    let enc = enc.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    if enc.is_undefined() || enc.is_null() {
        return enc_hex_stringify(ctx, Opt(Some(this.0)));
    }
    let Some(obj) = enc.as_object() else {
        return Err(throw_type(&ctx, "invalid CryptoJS encoder"));
    };
    let stringify_val: Value<'js> = obj.get("stringify")?;
    let Some(fn_obj) = stringify_val.into_function() else {
        return Err(throw_type(&ctx, "encoder must define stringify(wordArray)"));
    };
    fn_obj.call((This(enc), this.0))
}

fn wa_concat<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, other: Opt<Value<'js>>) -> Result<Value<'js>> {
    let mut bytes = word_array_bytes(&ctx, &this.0)?;
    let other_val = other.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    bytes.extend_from_slice(&word_array_bytes(&ctx, &other_val)?);
    Ok(new_word_array(&ctx, &bytes)?.into_value())
}

fn wa_clone<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let bytes = word_array_bytes(&ctx, &this.0)?;
    Ok(new_word_array(&ctx, &bytes)?.into_value())
}

fn enc_hex_stringify<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let bytes = word_array_bytes(&ctx, &val)?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    rquickjs::String::from_str(ctx, &hex).map(rquickjs::String::into_value)
}

fn enc_hex_parse<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let text = arg_str(&ctx, &val)?;
    let cleaned: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if !cleaned.len().is_multiple_of(2) {
        return Err(throw_syntax(
            &ctx,
            "CryptoJS.enc.Hex.parse requires an even number of hex characters",
        ));
    }
    let mut bytes = Vec::with_capacity(cleaned.len() / 2);
    for pair in cleaned.as_bytes().as_chunks::<2>().0 {
        let part = std::str::from_utf8(pair).map_err(|_| throw_syntax(&ctx, "invalid hex"))?;
        let byte = u8::from_str_radix(part, 16).map_err(|_| throw_syntax(&ctx, "invalid hex character"))?;
        bytes.push(byte);
    }
    Ok(new_word_array(&ctx, &bytes)?.into_value())
}

fn enc_b64_stringify<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let bytes = word_array_bytes(&ctx, &val)?;
    let encoded = STANDARD.encode(bytes);
    rquickjs::String::from_str(ctx, &encoded).map(rquickjs::String::into_value)
}

fn enc_b64_parse<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let text = arg_str(&ctx, &val)?;
    let bytes = STANDARD
        .decode(text.trim())
        .map_err(|err| throw_syntax(&ctx, &format!("invalid base64: {err}")))?;
    Ok(new_word_array(&ctx, &bytes)?.into_value())
}

fn enc_b64u_stringify<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let bytes = word_array_bytes(&ctx, &val)?;
    let encoded = URL_SAFE_NO_PAD.encode(bytes);
    rquickjs::String::from_str(ctx, &encoded).map(rquickjs::String::into_value)
}

fn enc_b64u_parse<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let text = arg_str(&ctx, &val)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(text.trim().trim_end_matches('='))
        .map_err(|err| throw_syntax(&ctx, &format!("invalid base64url: {err}")))?;
    Ok(new_word_array(&ctx, &bytes)?.into_value())
}

fn enc_utf8_stringify<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let bytes = word_array_bytes(&ctx, &val)?;
    let text = String::from_utf8(bytes).map_err(|err| throw_type(&ctx, &format!("malformed UTF-8 data: {err}")))?;
    rquickjs::String::from_str(ctx, &text).map(rquickjs::String::into_value)
}

fn enc_utf8_parse<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let text = arg_str(&ctx, &val)?;
    Ok(new_word_array(&ctx, text.as_bytes())?.into_value())
}

fn enc_latin1_stringify<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let bytes = word_array_bytes(&ctx, &val)?;
    let text: String = bytes.into_iter().map(char::from).collect();
    rquickjs::String::from_str(ctx, &text).map(rquickjs::String::into_value)
}

fn enc_latin1_parse<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let text = arg_str(&ctx, &val)?;
    let bytes: Vec<u8> = text.encode_utf16().map(|u| (u & 0xff) as u8).collect();
    Ok(new_word_array(&ctx, &bytes)?.into_value())
}

fn digest_md5<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let data = input_to_bytes(&ctx, &val)?;
    let digest = md5::Md5::digest(data);
    Ok(new_word_array(&ctx, &digest)?.into_value())
}

fn digest_sha1<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let data = input_to_bytes(&ctx, &val)?;
    let digest = sha1::Sha1::digest(data);
    Ok(new_word_array(&ctx, &digest)?.into_value())
}

fn digest_sha256<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let data = input_to_bytes(&ctx, &val)?;
    let digest = sha2::Sha256::digest(data);
    Ok(new_word_array(&ctx, &digest)?.into_value())
}

fn digest_sha512<'js>(ctx: Ctx<'js>, arg: Opt<Value<'js>>) -> Result<Value<'js>> {
    let val = arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let data = input_to_bytes(&ctx, &val)?;
    let digest = sha2::Sha512::digest(data);
    Ok(new_word_array(&ctx, &digest)?.into_value())
}

fn compute_hmac<'js, D: hmac::EagerHash>(
    ctx: &Ctx<'js>,
    msg_arg: Opt<Value<'js>>,
    key_arg: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    let msg_val = msg_arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let key_val = key_arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let message = input_to_bytes(ctx, &msg_val)?;
    let key = input_to_bytes(ctx, &key_val)?;
    let mut mac = hmac::Hmac::<D>::new_from_slice(&key)
        .map_err(|_| throw_error(ctx, "Error", "HMAC key initialization failed"))?;
    mac.update(&message);
    let out = mac.finalize().into_bytes();
    Ok(new_word_array(ctx, &out)?.into_value())
}

fn hmac_md5<'js>(ctx: Ctx<'js>, msg: Opt<Value<'js>>, key: Opt<Value<'js>>) -> Result<Value<'js>> {
    compute_hmac::<md5::Md5>(&ctx, msg, key)
}

fn hmac_sha1<'js>(ctx: Ctx<'js>, msg: Opt<Value<'js>>, key: Opt<Value<'js>>) -> Result<Value<'js>> {
    compute_hmac::<sha1::Sha1>(&ctx, msg, key)
}

fn hmac_sha256<'js>(ctx: Ctx<'js>, msg: Opt<Value<'js>>, key: Opt<Value<'js>>) -> Result<Value<'js>> {
    compute_hmac::<sha2::Sha256>(&ctx, msg, key)
}

fn hmac_sha512<'js>(ctx: Ctx<'js>, msg: Opt<Value<'js>>, key: Opt<Value<'js>>) -> Result<Value<'js>> {
    compute_hmac::<sha2::Sha512>(&ctx, msg, key)
}
