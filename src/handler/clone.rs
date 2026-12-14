use v8::{ValueDeserializerHelper, ValueSerializerHelper};

struct Clone;
impl v8::ValueSerializerImpl for Clone {
    fn throw_data_clone_error<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        message: v8::Local<'s, v8::String>,
    ) {
        let error = v8::Exception::error(scope, message);
        scope.throw_exception(error);
    }
}
impl v8::ValueDeserializerImpl for Clone {}

pub(super) fn structured_clone(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if args.length() == 0 || (args.length() > 1 && !args.get(1).is_undefined()) {
        if let Some(message) = v8::String::new(scope, "Expected a single value without transfers") {
            let error = v8::Exception::type_error(scope, message);
            scope.throw_exception(error);
        }
        return;
    }
    let ctx = scope.get_current_context();
    let writer = v8::ValueSerializer::new(scope, Box::new(Clone));
    writer.write_header();
    if writer.write_value(ctx, args.get(0)) != Some(true) {
        return;
    }
    let data = writer.release();
    let reader = v8::ValueDeserializer::new(scope, Box::new(Clone), &data);
    if reader.read_header(ctx) == Some(true)
        && let Some(value) = reader.read_value(ctx)
    {
        rv.set(value)
    }
}
