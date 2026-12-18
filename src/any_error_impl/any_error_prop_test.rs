//! Property tests of [`AnyError`]: it reads back from its encodings, its `Display` writes each error of the chain in
//! order, and converting a chain of `std::error::Error`s keeps every error of it.

use std::error::Error;
use std::fmt;
use std::iter::successors;

use proptest::arbitrary::any;
use proptest::collection::vec;
use proptest::option;
use proptest::prop_assert_eq;
use proptest::prop_oneof;
use proptest::proptest;
use proptest::strategy::Just;
use proptest::strategy::Strategy;

use super::AnyError;

/// A text: empty, a few letters and spaces, or any string.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![Just(String::new()), "[a-z ]{1,8}", any::<String>()]
}

/// One error without a source: an optional type, a message, up to three contexts, and an optional backtrace.
fn link() -> impl Strategy<Value = AnyError> {
    (option::of(text()), text(), vec(text(), 0..=3), option::of(text())).prop_map(|(typ, msg, context, backtrace)| {
        AnyError {
            typ,
            msg,
            source: None,
            context,
            backtrace,
        }
    })
}

/// An error with a chain of up to 8 sources.
fn any_error() -> impl Strategy<Value = AnyError> {
    vec(link(), 1..=9).prop_map(|links| {
        let chain = links.into_iter().rev().reduce(|source, mut error| {
            error.source = Some(Box::new(source));
            error
        });
        chain.expect("at least one link")
    })
}

/// Returns `error` and each of its sources, outermost first.
fn chain(error: &AnyError) -> Vec<&AnyError> {
    successors(Some(error), |error| error.source.as_deref()).collect()
}

/// The text that `Display` writes for `error` itself, without its source: its type, its message and its contexts.
/// The alternate form puts each context on a line of its own.
fn own_text(error: &AnyError, alternate: bool) -> String {
    let mut text = String::new();
    if let Some(typ) = &error.typ {
        text.push_str(&format!("{typ}: "));
    }
    text.push_str(&error.msg);
    for (i, context) in error.context.iter().enumerate() {
        if alternate {
            text.push_str(&format!("\n    while: {context}"));
        } else {
            let separator = if i > 0 { "," } else { "" };
            text.push_str(&format!("{separator} while: {context}"));
        }
    }
    text
}

/// A `std::error::Error` whose source is another one, to convert to an `AnyError`.
#[derive(Debug)]
struct Link {
    msg: String,
    source: Option<Box<Link>>,
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl Error for Link {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source.as_deref().map(|source| source as &(dyn Error + 'static))
    }
}

proptest! {
    /// An `AnyError`, with any texts and a chain of up to 8 sources, reads back from its JSON encoding.
    #[test]
    fn prop_any_error_reads_back_from_json(error in any_error()) {
        let json = serde_json::to_string(&error).expect("JSON encodes every error");
        prop_assert_eq!(serde_json::from_str::<AnyError>(&json).ok(), Some(error));
    }

    /// An `AnyError` reads back from its `rkyv` archive, which passes validation.
    #[cfg(feature = "rkyv")]
    #[test]
    fn prop_any_error_reads_back_from_rkyv(error in any_error()) {
        use rkyv::Deserialize;

        let bytes = rkyv::to_bytes::<_, 256>(&error).expect("rkyv archives every error");
        let archived = rkyv::check_archived_root::<AnyError>(&bytes[..]).expect("a valid archive");
        let decoded: AnyError = archived.deserialize(&mut rkyv::Infallible).expect("an infallible deserialization");
        prop_assert_eq!(decoded, error);
    }

    /// `Display` writes the text of each error of the chain, outermost first, joined by `; source: `, and the
    /// alternate form joins them by a line `source: `. `source()` walks the same chain.
    #[test]
    fn prop_display_writes_each_error_of_the_chain(error in any_error()) {
        let errors = chain(&error);

        let want = errors.iter().map(|error| own_text(error, false)).collect::<Vec<_>>().join("; source: ");
        prop_assert_eq!(error.to_string(), want);

        let want = errors.iter().map(|error| own_text(error, true)).collect::<Vec<_>>().join("\nsource: ");
        prop_assert_eq!(format!("{error:#}"), want);

        let outermost: &(dyn Error + 'static) = &error;
        let sources = successors(Some(outermost), |&error| error.source()).map(|error| error.to_string());
        let want = errors.iter().map(|error| error.to_string());
        prop_assert_eq!(sources.collect::<Vec<_>>(), want.collect::<Vec<_>>());
    }

    /// `Debug` writes what `Display` writes, then the backtrace, if the error has one.
    #[test]
    fn prop_debug_adds_the_backtrace(error in any_error()) {
        let want = match &error.backtrace {
            Some(backtrace) => format!("{error}\nbacktrace:\n{backtrace}"),
            None => error.to_string(),
        };
        prop_assert_eq!(format!("{error:?}"), want);
    }

    /// Converting a chain of up to 9 `std::error::Error`s keeps the message of each, the type name of the outermost,
    /// and no type for the sources. Converting an `AnyError` returns an equal one.
    #[test]
    fn prop_new_keeps_every_error_of_a_chain(msgs in vec(text(), 1..=9), error in any_error()) {
        let links = msgs.iter().rev().fold(None, |source, msg| {
            Some(Box::new(Link { msg: msg.clone(), source }))
        });
        let outermost = links.expect("at least one message");

        let converted = AnyError::new(outermost.as_ref());
        let errors = chain(&converted);
        prop_assert_eq!(errors.iter().map(|error| error.msg.clone()).collect::<Vec<_>>(), msgs);

        let types = errors.iter().map(|error| error.typ.clone()).collect::<Vec<_>>();
        let mut want = vec![None; types.len()];
        want[0] = Some(std::any::type_name::<Link>().to_string());
        prop_assert_eq!(types, want);
        prop_assert_eq!(errors.iter().map(|error| error.context.len()).sum::<usize>(), 0);

        prop_assert_eq!(AnyError::new(&error), error);
    }
}
