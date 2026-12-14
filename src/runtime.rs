use crate::{Grant, control::Host, images::Sink, script};
use anyhow::{Result, anyhow, ensure};
use rquickjs::{
    self as js, CaughtError, Coerced, Context, Ctx, Exception, Function, Promise, Runtime, TypedArray,
    context::EvalOptions, function::Constructor,
};
use rustix::process::Resource;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::RefCell,
    fs::File,
    rc::Rc,
    time::{Duration, Instant},
};

pub enum Program<'a> {
    Inline { code: &'a str, ts: bool, check: bool },
    Saved(&'a str),
}

pub fn run(grant: Grant, program: Program, input: &str, trace: Option<File>, sink: Sink) -> Value {
    let deadline = Instant::now() + Duration::from_millis(grant.timeout_ms.into());
    unsafe {
        libc::alarm(grant.timeout_ms.div_ceil(1000) + 2);
    }
    let images = grant.images();
    let host = Rc::new(RefCell::new(Host::new(grant, deadline, trace, sink)));
    let result = (|| -> Result<Value> {
        ensure!(input.len() <= script::MAX_INPUT, "Input exceeds 64 KiB");
        ensure!(
            serde_json::from_str::<Value>(input).is_ok_and(|v| v.is_object()),
            "Expected a JSON input object"
        );
        let source = match program {
            Program::Inline { code, ts, check } => Cow::Owned(script::prepare(code, ts, check)?),
            Program::Saved(source) => Cow::Borrowed(source),
        };
        script::limit(Resource::As, 384 << 20)?;
        let runtime = Runtime::new()?;
        runtime.set_memory_limit(32 << 20);
        runtime.set_max_stack_size(512 << 10);
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
        let output = Context::full(&runtime)?.with(|ctx| {
            evaluate(&ctx, host.clone(), &source, input, images).map_err(|e| describe(&ctx, e))
        })?;
        ensure!(output.len() <= 64 << 10, "Result exceeds output limit. Return a smaller summary.");
        let value: Value = serde_json::from_str(&output)?;
        ensure!(within_depth(&value, 64), "Result exceeds 64 levels");
        Ok(value)
    })();
    unsafe {
        libc::alarm(0);
    }
    let mut reply = match result {
        _ if Instant::now() >= deadline => json!({"error":"Program timed out"}),
        Ok(v) => json!({"result":v}),
        Err(e) => json!({"error":e.to_string()}),
    };
    let mut host = host.borrow_mut();
    reply["calls"] = host.calls.into();
    reply["actions"] = host.actions.into();
    if !host.sink.images.is_empty() {
        reply["images"] = std::mem::take(&mut host.sink.images).into()
    }
    reply
}

pub fn within_depth(v: &Value, n: u8) -> bool {
    n > 0
        && match v {
            Value::Array(a) => a.iter().all(|v| within_depth(v, n - 1)),
            Value::Object(o) => o.values().all(|v| within_depth(v, n - 1)),
            _ => true,
        }
}

fn evaluate<'js>(
    ctx: &Ctx<'js>,
    host: Rc<RefCell<Host>>,
    source: &str,
    input: &str,
    images: bool,
) -> js::Result<String> {
    let api: Function = ctx.eval(include_str!("api.js"))?;
    let pixels = host.clone();
    let invoke = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: String| {
        host.borrow_mut()
            .call(&args)
            .map(|v| v.to_string())
            .map_err(|e| Exception::throw_type(&ctx, &e.to_string()))
    })?;
    let read = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: String, array: Constructor<'js>| {
        let mut host = pixels.borrow_mut();
        let (frame, rect @ [_, _, w, h]) =
            host.region(&args).map_err(|e| Exception::throw_type(&ctx, &e.to_string()))?;
        let data: TypedArray<u32> = array.construct((w * h,))?;
        let mut out = data
            .as_raw()
            .filter(|p| p.len() == w * h * 4)
            .ok_or_else(|| Exception::throw_type(&ctx, "Invalid pixel buffer"))?;
        // The fresh array stays on the JS heap. No JS runs while we fill its storage.
        crate::images::copy_pixels(frame, rect, unsafe { out.as_mut() });
        Ok::<_, js::Error>(data)
    })?;
    api.call::<_, ()>((invoke, read, ctx.json_parse(input)?, images))?;
    let mut options = EvalOptions::default();
    options.filename = Some("program.js".into());
    let promise: Promise = ctx.eval_with_options(source, options)?;
    let v: js::Value = promise.finish()?;
    Ok(ctx.json_stringify(v)?.map(|s| s.to_string()).transpose()?.unwrap_or_else(|| "null".into()))
}

fn describe(ctx: &Ctx, e: js::Error) -> anyhow::Error {
    let err = CaughtError::from_error(ctx, e);
    let mut message = match err {
        CaughtError::Error(js::Error::WouldBlock) => "Unresolved Promise".to_string(),
        CaughtError::Error(e) => e.to_string(),
        CaughtError::Value(v) => {
            v.get::<Coerced<String>>().map(|s| s.0).unwrap_or_else(|_| "Script threw".into())
        }
        CaughtError::Exception(e) => {
            let mut msg = e.as_object().get::<_, Coerced<String>>("name").map(|s| s.0).unwrap_or_default();
            if let Some(text) = e.message() {
                msg.push_str(&format!(": {text}"));
            }
            if let Some(stack) = e.stack()
                && let Some((_, site)) = stack.split_once("program.js:")
                && let Some((line, col)) = site.split_once(':')
                && let Ok(n) = line.parse::<usize>()
            {
                let col = col.chars().take_while(char::is_ascii_digit).take(8).collect::<String>();
                msg.push_str(&format!(" (program.js:{}:{col})", n.saturating_sub(1)));
            }
            msg
        }
    };
    message.truncate(message.floor_char_boundary(2048));
    anyhow!(message)
}
