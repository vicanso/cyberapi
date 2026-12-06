//! `CryptoJS` compatibility shim backed by workspace Rust hash/HMAC crates.

use crate::state::arg_str;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use boa_engine::object::ObjectInitializer;
use boa_engine::object::builtins::JsArray;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsArgs, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, js_string};
use hmac::{KeyInit as _, Mac as _};
use md5::Digest as _;

pub(crate) fn build_crypto_js(context: &mut Context) -> JsObject {
    let enc = build_enc(context);
    let word_array_ns = ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(word_array_create), js_string!("create"), 2)
        .build();
    let lib = ObjectInitializer::new(context)
        .property(js_string!("WordArray"), word_array_ns, Attribute::all())
        .build();

    ObjectInitializer::new(context)
        .property(js_string!("enc"), enc, Attribute::all())
        .property(js_string!("lib"), lib, Attribute::all())
        .function(NativeFunction::from_fn_ptr(digest_md5), js_string!("MD5"), 1)
        .function(NativeFunction::from_fn_ptr(digest_sha1), js_string!("SHA1"), 1)
        .function(NativeFunction::from_fn_ptr(digest_sha256), js_string!("SHA256"), 1)
        .function(NativeFunction::from_fn_ptr(digest_sha512), js_string!("SHA512"), 1)
        .function(NativeFunction::from_fn_ptr(hmac_md5), js_string!("HmacMD5"), 2)
        .function(NativeFunction::from_fn_ptr(hmac_sha1), js_string!("HmacSHA1"), 2)
        .function(NativeFunction::from_fn_ptr(hmac_sha256), js_string!("HmacSHA256"), 2)
        .function(NativeFunction::from_fn_ptr(hmac_sha512), js_string!("HmacSHA512"), 2)
        .build()
}

fn build_enc(context: &mut Context) -> JsObject {
    let hex = make_encoder("Hex", enc_hex_stringify, enc_hex_parse, context);
    let base64 = make_encoder("Base64", enc_b64_stringify, enc_b64_parse, context);
    let base64url = make_encoder("Base64url", enc_b64u_stringify, enc_b64u_parse, context);
    let utf8 = make_encoder("Utf8", enc_utf8_stringify, enc_utf8_parse, context);
    let latin1 = make_encoder("Latin1", enc_latin1_stringify, enc_latin1_parse, context);

    ObjectInitializer::new(context)
        .property(js_string!("Hex"), hex, Attribute::all())
        .property(js_string!("Base64"), base64, Attribute::all())
        .property(js_string!("Base64url"), base64url, Attribute::all())
        .property(js_string!("Utf8"), utf8, Attribute::all())
        .property(js_string!("Latin1"), latin1, Attribute::all())
        .build()
}

fn make_encoder(
    kind: &str,
    stringify: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
    parse: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
    context: &mut Context,
) -> JsObject {
    ObjectInitializer::new(context)
        .property(js_string!("__cyberapiEnc"), js_string!(kind), Attribute::empty())
        .function(NativeFunction::from_fn_ptr(stringify), js_string!("stringify"), 1)
        .function(NativeFunction::from_fn_ptr(parse), js_string!("parse"), 1)
        .build()
}

fn new_word_array(bytes: &[u8], context: &mut Context) -> JsObject {
    let mut words = Vec::with_capacity(bytes.len().div_ceil(4));
    for chunk in bytes.chunks(4) {
        let mut buf = [0u8; 4];
        buf[..chunk.len()].copy_from_slice(chunk);
        words.push(JsValue::from(i32::from_be_bytes(buf)));
    }
    let words_arr = JsArray::from_iter(words, context);
    let sig_bytes = i32::try_from(bytes.len()).unwrap_or(i32::MAX);
    ObjectInitializer::new(context)
        .property(js_string!("words"), words_arr, Attribute::all())
        .property(js_string!("sigBytes"), sig_bytes, Attribute::all())
        .property(js_string!("__cyberapiWordArray"), true, Attribute::empty())
        .function(NativeFunction::from_fn_ptr(wa_to_string), js_string!("toString"), 1)
        .function(NativeFunction::from_fn_ptr(wa_concat), js_string!("concat"), 1)
        .function(NativeFunction::from_fn_ptr(wa_clone), js_string!("clone"), 0)
        .build()
}

fn is_word_array(val: &JsValue, context: &mut Context) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    if obj
        .get(js_string!("__cyberapiWordArray"), context)
        .ok()
        .and_then(|v| v.as_boolean())
        == Some(true)
    {
        return true;
    }
    obj.has_own_property(js_string!("words"), context).unwrap_or(false)
        && obj.has_own_property(js_string!("sigBytes"), context).unwrap_or(false)
}

fn word_array_bytes(val: &JsValue, context: &mut Context) -> JsResult<Vec<u8>> {
    let Some(obj) = val.as_object() else {
        return Err(JsNativeError::typ()
            .with_message("expected a CryptoJS WordArray")
            .into());
    };
    let words_val = obj.get(js_string!("words"), context)?;
    let words_obj = words_val
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("WordArray.words must be an Array"))?;
    let sig_bytes_val = obj.get(js_string!("sigBytes"), context)?;
    let sig_bytes = if let Some(n) = sig_bytes_val.as_number() {
        usize::try_from(n as i64).unwrap_or(0)
    } else {
        let len = crate::state::array_len(&words_obj, context)?;
        usize::try_from(len.saturating_mul(4)).unwrap_or(0)
    };
    let len = crate::state::array_len(&words_obj, context)?;
    let mut out = Vec::with_capacity(sig_bytes);
    for idx in 0..len {
        if out.len() >= sig_bytes {
            break;
        }
        let word = words_obj.get(idx, context)?.to_i32(context)?;
        out.extend_from_slice(&word.to_be_bytes());
    }
    out.truncate(sig_bytes);
    Ok(out)
}

fn input_to_bytes(val: &JsValue, context: &mut Context) -> JsResult<Vec<u8>> {
    if is_word_array(val, context) {
        word_array_bytes(val, context)
    } else {
        Ok(arg_str(val, context)?.into_bytes())
    }
}

fn word_array_create(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let first = args.get_or_undefined(0);
    if first.is_undefined() || first.is_null() {
        return Ok(new_word_array(&[], context).into());
    }
    let obj = first
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("WordArray.create expects an array of words"))?;
    let len = crate::state::array_len(&obj, context)?;
    let mut raw = Vec::with_capacity(usize::try_from(len * 4).unwrap_or(0));
    for idx in 0..len {
        let w = obj.get(idx, context)?.to_i32(context)?;
        raw.extend_from_slice(&w.to_be_bytes());
    }
    let sig_bytes = if let Some(sb) = args.get(1).and_then(|v| v.as_number()) {
        usize::try_from(sb as i64).unwrap_or(raw.len()).min(raw.len())
    } else {
        raw.len()
    };
    Ok(new_word_array(&raw[..sig_bytes], context).into())
}

fn wa_to_string(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let enc = args.get_or_undefined(0);
    if enc.is_undefined() || enc.is_null() {
        return enc_hex_stringify(this, std::slice::from_ref(this), context);
    }
    let Some(obj) = enc.as_object() else {
        return Err(JsNativeError::typ().with_message("invalid CryptoJS encoder").into());
    };
    let stringify = obj.get(js_string!("stringify"), context)?;
    let Some(fn_obj) = stringify.as_callable() else {
        return Err(JsNativeError::typ()
            .with_message("encoder must define stringify(wordArray)")
            .into());
    };
    fn_obj.call(&enc.clone(), std::slice::from_ref(this), context)
}

fn wa_concat(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut bytes = word_array_bytes(this, context)?;
    let other = args.get_or_undefined(0);
    bytes.extend_from_slice(&word_array_bytes(other, context)?);
    Ok(new_word_array(&bytes, context).into())
}

fn wa_clone(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let bytes = word_array_bytes(this, context)?;
    Ok(new_word_array(&bytes, context).into())
}

fn enc_hex_stringify(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let bytes = word_array_bytes(args.get_or_undefined(0), context)?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(JsValue::from(js_string!(hex.as_str())))
}

fn enc_hex_parse(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let cleaned: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if !cleaned.len().is_multiple_of(2) {
        return Err(JsNativeError::syntax()
            .with_message("CryptoJS.enc.Hex.parse requires an even number of hex characters")
            .into());
    }
    let mut bytes = Vec::with_capacity(cleaned.len() / 2);
    for pair in cleaned.as_bytes().as_chunks::<2>().0 {
        let part = std::str::from_utf8(pair).map_err(|_| JsNativeError::syntax().with_message("invalid hex"))?;
        let byte =
            u8::from_str_radix(part, 16).map_err(|_| JsNativeError::syntax().with_message("invalid hex character"))?;
        bytes.push(byte);
    }
    Ok(new_word_array(&bytes, context).into())
}

fn enc_b64_stringify(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let bytes = word_array_bytes(args.get_or_undefined(0), context)?;
    let encoded = STANDARD.encode(bytes);
    Ok(JsValue::from(js_string!(encoded.as_str())))
}

fn enc_b64_parse(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let bytes = STANDARD
        .decode(text.trim())
        .map_err(|err| JsNativeError::syntax().with_message(format!("invalid base64: {err}")))?;
    Ok(new_word_array(&bytes, context).into())
}

fn enc_b64u_stringify(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let bytes = word_array_bytes(args.get_or_undefined(0), context)?;
    let encoded = URL_SAFE_NO_PAD.encode(bytes);
    Ok(JsValue::from(js_string!(encoded.as_str())))
}

fn enc_b64u_parse(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(text.trim().trim_end_matches('='))
        .map_err(|err| JsNativeError::syntax().with_message(format!("invalid base64url: {err}")))?;
    Ok(new_word_array(&bytes, context).into())
}

fn enc_utf8_stringify(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let bytes = word_array_bytes(args.get_or_undefined(0), context)?;
    let text = String::from_utf8(bytes)
        .map_err(|err| JsNativeError::typ().with_message(format!("malformed UTF-8 data: {err}")))?;
    Ok(JsValue::from(js_string!(text.as_str())))
}

fn enc_utf8_parse(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    Ok(new_word_array(text.as_bytes(), context).into())
}

fn enc_latin1_stringify(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let bytes = word_array_bytes(args.get_or_undefined(0), context)?;
    let text: String = bytes.into_iter().map(char::from).collect();
    Ok(JsValue::from(js_string!(text.as_str())))
}

fn enc_latin1_parse(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let bytes: Vec<u8> = text.encode_utf16().map(|u| (u & 0xff) as u8).collect();
    Ok(new_word_array(&bytes, context).into())
}

fn digest_md5(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let data = input_to_bytes(args.get_or_undefined(0), context)?;
    let digest = md5::Md5::digest(data);
    Ok(new_word_array(&digest, context).into())
}

fn digest_sha1(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let data = input_to_bytes(args.get_or_undefined(0), context)?;
    let digest = sha1::Sha1::digest(data);
    Ok(new_word_array(&digest, context).into())
}

fn digest_sha256(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let data = input_to_bytes(args.get_or_undefined(0), context)?;
    let digest = sha2::Sha256::digest(data);
    Ok(new_word_array(&digest, context).into())
}

fn digest_sha512(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let data = input_to_bytes(args.get_or_undefined(0), context)?;
    let digest = sha2::Sha512::digest(data);
    Ok(new_word_array(&digest, context).into())
}

fn compute_hmac<D: hmac::EagerHash>(args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let message = input_to_bytes(args.get_or_undefined(0), context)?;
    let key = input_to_bytes(args.get_or_undefined(1), context)?;
    let mut mac = hmac::Hmac::<D>::new_from_slice(&key)
        .map_err(|_| JsNativeError::error().with_message("HMAC key initialization failed"))?;
    mac.update(&message);
    let out = mac.finalize().into_bytes();
    Ok(new_word_array(&out, context).into())
}

fn hmac_md5(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    compute_hmac::<md5::Md5>(args, context)
}

fn hmac_sha1(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    compute_hmac::<sha1::Sha1>(args, context)
}

fn hmac_sha256(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    compute_hmac::<sha2::Sha256>(args, context)
}

fn hmac_sha512(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    compute_hmac::<sha2::Sha512>(args, context)
}
