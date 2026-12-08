use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, Once, mpsc},
    thread,
};

use serde::Serialize;

use crate::{RenderError, RenderedPage};

type Job = Box<dyn FnOnce(&mut Runtime) + Send>;

pub(crate) struct Pool(mpsc::Sender<Job>);

impl Pool {
    pub(crate) fn new(bundle: &'static str, count: usize) -> io::Result<Self> {
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected at least one V8 worker",
            ));
        }
        // Page submission permits bound the number of outstanding jobs. Dropping
        // the site's sender wakes the workers and releases their thread-owned isolates.
        let (send, receive) = mpsc::channel::<Job>();
        let receive = Arc::new(Mutex::new(receive));
        for n in 0..count {
            let receive = receive.clone();
            let (started, status) = mpsc::sync_channel(0);
            thread::Builder::new()
                .name(format!("rustjx-v8-{n}"))
                .stack_size(crate::SSR_STACK_SIZE)
                .spawn(move || {
                    let mut runtime = match Runtime::new(bundle) {
                        Ok(runtime) => runtime,
                        Err(error) => {
                            let _ = started.send(Err(io::Error::other(error)));
                            return;
                        }
                    };
                    if started.send(Ok(())).is_err() {
                        return;
                    }
                    loop {
                        let next = receive.lock().unwrap().recv();
                        let Ok(job) = next else { break };
                        // A user-provided serializer can panic. Dropping its
                        // response channel fails only that request.
                        let _ = catch_unwind(AssertUnwindSafe(|| job(&mut runtime)));
                    }
                })?;
            status.recv().map_err(io::Error::other)??;
        }
        Ok(Self(send))
    }

    pub(crate) fn submit(&self, job: impl FnOnce(&mut Runtime) + Send + 'static) -> io::Result<()> {
        self.0
            .send(Box::new(job))
            .map_err(|_| io::Error::other("V8 workers stopped"))
    }
}

pub(crate) struct Runtime {
    // Drop the persistent handle before disposing its isolate.
    script: v8::Global<v8::UnboundScript>,
    isolate: v8::OwnedIsolate,
}

impl Runtime {
    pub(crate) fn new(bundle: &str) -> Result<Self, RenderError> {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            v8::V8::initialize_platform(v8::new_default_platform(1, false).make_shared());
            v8::V8::initialize();
        });
        let mut isolate = v8::Isolate::new(Default::default());
        let script = {
            v8::scope!(let scope, &mut isolate);
            let context = v8::Context::new(scope, Default::default());
            let scope = &mut v8::ContextScope::new(scope, context);
            v8::tc_scope!(let tc, scope);
            let source = v8::String::new(tc, bundle).ok_or_else(|| {
                RenderError::Bundle("server bundle exceeds V8 string limit".into())
            })?;
            let mut source = v8::script_compiler::Source::new(source, None);
            let script = v8::script_compiler::compile_unbound_script(
                tc,
                &mut source,
                v8::script_compiler::CompileOptions::EagerCompile,
                v8::script_compiler::NoCacheReason::NoReason,
            )
            .ok_or_else(|| {
                RenderError::Bundle(
                    tc.message()
                        .map(|m| m.get(tc).to_rust_string_lossy(tc))
                        .unwrap_or_else(|| "could not compile server bundle".into()),
                )
            })?;
            v8::Global::new(tc, script)
        };
        Ok(Self { script, isolate })
    }

    pub(crate) fn render(&mut self, props: &impl Serialize) -> Result<RenderedPage, RenderError> {
        let json = serde_json::to_string(&serde_json::to_value(props)?)?;
        v8::scope!(let scope, &mut self.isolate);
        let context = v8::Context::new(scope, Default::default());
        let scope = &mut v8::ContextScope::new(scope, context);
        v8::tc_scope!(let tc, scope);
        let script = v8::Local::new(tc, &self.script).bind_to_current_context(tc);
        let result = (|| {
            script.run(tc).ok_or("could not initialize server bundle")?;
            let name =
                v8::String::new(tc, "rustjxRender").ok_or("could not allocate function name")?;
            let value = context
                .global(tc)
                .get(tc, name.into())
                .ok_or("could not read rustjxRender")?;
            let function = v8::Local::<v8::Function>::try_from(value)
                .map_err(|_| "missing rustjxRender function")?;
            let json_string = v8::String::new(tc, &json).ok_or("props exceed V8 string limit")?;
            let argument = v8::json::parse(tc, json_string).ok_or("could not read page props")?;
            let receiver = v8::undefined(tc).into();
            let output = function
                .call(tc, receiver, &[argument])
                .ok_or("rustjxRender failed")?;
            v8::Local::<v8::String>::try_from(output)
                .map(|s| s.to_rust_string_lossy(tc))
                .map_err(|_| "rustjxRender must return a string")
        })();
        let html = result.map_err(|reason| {
            RenderError::Bundle(
                tc.message()
                    .map(|m| m.get(tc).to_rust_string_lossy(tc))
                    .unwrap_or_else(|| String::from(reason)),
            )
        })?;
        Ok(RenderedPage {
            html,
            props_json: json.replace('<', "\\u003c"),
        })
    }
}
