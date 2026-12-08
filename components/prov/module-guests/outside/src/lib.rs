//! The outside-part runner (`D-M1`): what every provider's outside part is built on.
//!
//! A module is two parts (`F-013`). The sandboxed part computes and has one route out, the outside request. The outside
//! part does the module's outside interaction: it is the only part that reaches a destination, a secret or the
//! provider's state, and only through the platform's imports of the binding's `outside` world, each checked against the
//! running declaration and recorded (`REQ-MDL-6`, `REQ-MDL-8`).
//!
//! This crate is that world's side of every outside part, so a provider's own code says only what each of its outside
//! operations does. The runner:
//!
//! - reads each outside request (`urn:rutent:module-interface:outside-request`) and writes its outside response,
//!   which always echoes the request's transaction and operation, so the sandboxed part can match what comes back to
//!   what it asked;
//! - hands the provider's [`Part`] the operation and its arguments, and the platform for that request ([`Served`]): the
//!   secrets the operation declares, its destinations, and the provider's state;
//! - turns what the part returns ([`Outcome`]) into the contract's outcome.
//!
//! It holds no provider's logic and no key of its own, and it offers no way to sign: the platform signs a module's
//! results with the provider's statement key itself (`sign_result`), and the advertising key never reaches a running
//! module (`THR-4`). A provider that must sign something of its own, such as a public network's transaction, looks
//! its declared key up for the request in flight and signs inside its part, under its own limits.
//!
//! [`perform`] and [`start`] are the runner itself, over any [`Platform`]; [`Wasm`] is the platform's imports inside a
//! component; [`export_part!`] makes a crate's component export a [`Part`] through them.

use std::fmt;

use serde_json::{Map, Value, json};

pub use serde_json;

/// The binding's `outside` world, as `wit-bindgen` makes it. A provider's crate reaches it through [`export_part!`].
#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        world: "outside",
        path: "../../src/module/wit",
        pub_export_macro: true,
        default_bindings_module: "rutent_outside::bindings",
    });
}

/// A destination's scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// HTTPS.
    Https,
    /// Secure WebSocket.
    Wss,
}

/// An HTTP method an outside part may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// PUT.
    Put,
    /// PATCH.
    Patch,
    /// DELETE.
    Delete,
}

/// One request header. A sensitive one is a credential: the platform drops it when a redirect leaves the destination.
#[derive(Clone, PartialEq, Eq)]
pub struct Header {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: String,
    /// Whether it is a credential.
    pub sensitive: bool,
}

impl fmt::Debug for Header {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Header")
            .field("name", &self.name)
            .field(
                "value",
                if self.sensitive {
                    &"<sensitive>"
                } else {
                    &self.value
                },
            )
            .finish()
    }
}

/// One outbound request: its method, an origin-form target (a path, with its query if any), headers and a body. It names
/// no host: the [`Endpoint`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The target, starting with `/`.
    pub path: String,
    /// The headers.
    pub headers: Vec<Header>,
    /// The body.
    pub body: String,
}

/// What a destination answered: the last hop's status, the headers the platform kept, and the body, whole and within
/// the cap the declaration gives the destination. A status outside `2xx` is an answer too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The status.
    pub status: u16,
    /// The headers the platform kept: never a credential.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

/// How an outbound call that brought no answer back ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// The platform sent the request, or may have, and no usable answer came back: it may have been acted on.
    Unknown,
    /// The platform sent nothing.
    Refused,
}

/// Why a secret wasn't answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretRefusal {
    /// The operation doesn't declare it.
    Undeclared,
    /// The store holds no such secret.
    NotFound,
    /// The store couldn't be asked: whether the secret exists isn't known.
    StoreUnavailable,
}

/// A state entry as it stands: its value and its version. A key nobody wrote has version `0` where a seed layer holds
/// it; each write makes the next version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The value.
    pub value: String,
    /// The version.
    pub version: u64,
}

/// Why a state write wasn't made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// The entry doesn't hold the version expected (or exists where none was expected): nothing was written; read the
    /// entry again for its version.
    Conflict,
    /// The write would take the provider past its declared bounds. Recorded.
    OverBound,
    /// The store couldn't be written: nothing is known to have been written.
    Unavailable,
    /// It may or may not have been written: read the entry again, then retry. Finding the version there does not mean
    /// the write is durable.
    Unknown,
}

/// How a cross-module call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallOutcome {
    /// The callee answered.
    Delivered,
    /// No answer came: what the callee did is not known.
    Unanswered,
    /// The platform passed nothing on.
    Refused,
}

/// Why an outside request was refused, as the contract names the reasons (`refusal_reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// An operation the module doesn't declare.
    UndeclaredOperation,
    /// A destination the operation doesn't declare.
    UndeclaredDestination,
    /// A secret the operation doesn't declare.
    UndeclaredSecret,
    /// A connected address outside the destination's declared addresses.
    AddressNotAllowed,
    /// A redirect to a destination the operation doesn't declare.
    RedirectToUndeclaredDestination,
    /// A limit reached.
    LimitReached,
    /// A peer that didn't prove it is the declared host.
    PeerNotVerified,
    /// A request that won't be sent whatever the destination.
    RequestNotAllowed,
    /// A response past the destination's cap.
    ResponseTooLarge,
}

impl Reason {
    /// Its name in the contract.
    pub fn name(self) -> &'static str {
        match self {
            Reason::UndeclaredOperation => "undeclared_operation",
            Reason::UndeclaredDestination => "undeclared_destination",
            Reason::UndeclaredSecret => "undeclared_secret",
            Reason::AddressNotAllowed => "address_not_allowed",
            Reason::RedirectToUndeclaredDestination => "redirect_to_undeclared_destination",
            Reason::LimitReached => "limit_reached",
            Reason::PeerNotVerified => "peer_not_verified",
            Reason::RequestNotAllowed => "request_not_allowed",
            Reason::ResponseTooLarge => "response_too_large",
        }
    }
}

/// What an outside operation came to, as the provider's part says it.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It was carried out: what the destination answered, as the part reads it.
    Completed(Map<String, Value>),
    /// The destination answered that it was not carried out, with what it answered.
    Failed(Map<String, Value>),
    /// No answer came, and whether it took effect is not known. Never a guess: a movement that may have happened is
    /// unknown, not failed (`REQ-ORD-1`).
    Unknown,
    /// It was refused before anything was sent.
    Refused(Reason),
}

impl Outcome {
    /// `body` completed: an object as it is, anything else under `value`.
    pub fn completed(body: Value) -> Self {
        Outcome::Completed(object(body))
    }

    /// `body` failed: an object as it is, anything else under `value`.
    pub fn failed(body: Value) -> Self {
        Outcome::Failed(object(body))
    }

    fn to_json(&self) -> Value {
        match self {
            Outcome::Completed(body) => json!({ "status": "completed", "body": body }),
            Outcome::Failed(body) => json!({ "status": "failed", "body": body }),
            Outcome::Unknown => json!({ "status": "unknown" }),
            Outcome::Refused(reason) => json!({ "status": "refused", "reason": reason.name() }),
        }
    }
}

fn object(body: Value) -> Map<String, Value> {
    match body {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".to_owned(), other);
            map
        }
    }
}

/// A secret's value, as the credential proxy answered it for the request in flight. It is never printed, and its own
/// bytes are overwritten when it is dropped. A request that carries it holds a copy: [`Endpoint::post_json`] overwrites
/// the header it built once the call returns, but the copy the binding passes to the platform is the binding's, and is
/// only freed. Use it for that request and drop it: keep no copy of your own.
pub struct Secret(String);

impl Secret {
    /// The value, to put where the request needs it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        overwrite(&mut self.0);
    }
}

/// Overwrites `text`'s bytes with zeroes, in a way the compiler doesn't drop as a dead store.
fn overwrite(text: &mut String) {
    // SAFETY: zeroes are valid UTF-8, and the string is not read again for what it held.
    let bytes = unsafe { text.as_mut_vec() };
    for byte in bytes.iter_mut() {
        // SAFETY: a valid, aligned pointer into the string's own buffer.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

/// The platform's imports, as the runner uses them: inside a component they are [`Wasm`]; a test gives its own.
pub trait Platform {
    /// `proxy.look-up`: the secret `name`, for `transaction` and the outside `operation` being served.
    fn look_up(
        &mut self,
        transaction: &str,
        operation: &str,
        name: &str,
    ) -> Result<String, SecretRefusal>;
    /// `state.read`: the provider's own state entry `key`.
    fn read(&mut self, key: &str) -> Option<String>;
    /// `state.get`: the provider's own state entry `key` with its version.
    fn get(&mut self, key: &str) -> Option<Entry>;
    /// `state.write`: `value` to the provider's entry `key` if it holds version `expected` (`None`: the key must not
    /// exist yet), durable before it returns; the version it made.
    fn write(&mut self, key: &str, value: &str, expected: Option<u64>) -> Result<u64, WriteError>;
    /// `egress.call`: one outbound call for `operation` to the destination `scheme://host:port`.
    fn call(
        &mut self,
        operation: &str,
        scheme: Scheme,
        host: &str,
        port: u16,
        request: &Request,
    ) -> Result<Response, NoAnswer>;
    /// `modules.call`: ask the provider `callee`'s module one operation kind.
    fn call_module(&mut self, callee: &str, kind: &str) -> CallOutcome;
    /// `clock.now`: now, by Core's clock, as RFC 3339 UTC; none where it gives no time (`T-031-12`).
    fn now(&mut self) -> Option<String>;
}

/// What a part reaches at its start: nothing of the platform. No outside request is in flight, and the platform answers
/// a secret, a destination or a state read only for one, so a part keeps no records loaded at start: it reads what it
/// needs on its first request ([`Served::entry`]), where the read is checked and recorded. A part may still refuse to
/// start, for its own reasons.
pub struct Setup<'a> {
    _start: std::marker::PhantomData<&'a mut ()>,
}

/// The platform, for the one outside request being served: its transaction and operation, the secrets the operation
/// declares, its destinations, and the provider's state. The platform checks each use against the running declaration
/// and records it; nothing here widens what it allows.
pub struct Served<'a> {
    platform: &'a mut dyn Platform,
    transaction: String,
    operation: String,
}

impl Served<'_> {
    /// The request's transaction.
    pub fn transaction(&self) -> &str {
        &self.transaction
    }

    /// The request's outside operation.
    pub fn operation(&self) -> &str {
        &self.operation
    }

    /// The secret `name`, which the operation must declare, looked up now for this request.
    pub fn secret(&mut self, name: &str) -> Result<Secret, SecretRefusal> {
        self.platform
            .look_up(&self.transaction, &self.operation, name)
            .map(Secret)
    }

    /// The provider's state entry `key`, if any.
    pub fn state(&mut self, key: &str) -> Option<String> {
        self.platform.read(key)
    }

    /// The provider's state entry `key` with its version, if any.
    pub fn entry(&mut self, key: &str) -> Option<Entry> {
        self.platform.get(key)
    }

    /// A conditional write: `value` to `key` if the entry holds version `expected` now (`None`: the key must not exist
    /// yet), durable before it returns; the version it made. Never a blind put: on [`WriteError::Conflict`] or
    /// [`WriteError::Unknown`], read [`Served::entry`] again before deciding.
    pub fn write(
        &mut self,
        key: &str,
        value: &str,
        expected: Option<u64>,
    ) -> Result<u64, WriteError> {
        self.platform.write(key, value, expected)
    }

    /// The destination `https://host:port`, which the operation must declare.
    pub fn endpoint(&mut self, host: &str, port: u16) -> Endpoint<'_> {
        self.endpoint_with(Scheme::Https, host, port)
    }

    /// The destination `scheme://host:port`, which the operation must declare.
    pub fn endpoint_with(&mut self, scheme: Scheme, host: &str, port: u16) -> Endpoint<'_> {
        Endpoint {
            platform: &mut *self.platform,
            operation: &self.operation,
            scheme,
            host: host.to_owned(),
            port,
        }
    }

    /// Now, by Core's clock, as RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`), or none where Core's clock gives no time: never a
    /// guess. It decides nothing of Core's (deadlines, a part declared stuck, a session's end): a time that changes the
    /// part's answer, such as a quote's expiry, goes in the answer, so Core records it.
    pub fn now(&mut self) -> Option<String> {
        self.platform.now()
    }

    /// Asks the provider `callee`'s module one operation kind, as the route and the release declare.
    pub fn call_module(&mut self, callee: &str, kind: &str) -> CallOutcome {
        self.platform.call_module(callee, kind)
    }
}

/// One declared destination, for the request being served.
pub struct Endpoint<'s> {
    platform: &'s mut dyn Platform,
    operation: &'s str,
    scheme: Scheme,
    host: String,
    port: u16,
}

impl Endpoint<'_> {
    /// Sends `request` and returns what the destination answered, or how the call ended without an answer.
    pub fn send(&mut self, request: &Request) -> Result<Response, NoAnswer> {
        self.platform
            .call(self.operation, self.scheme, &self.host, self.port, request)
    }

    /// A GET of `path`: the status and the body as text. `Err` when no answer came back, or the body isn't UTF-8. The
    /// shape of the providers' own `Transport::get`.
    pub fn get(&mut self, path: &str) -> Result<(u16, String), String> {
        self.text(&Request {
            method: Method::Get,
            path: path.to_owned(),
            headers: vec![accept_json()],
            body: String::new(),
        })
    }

    /// A POST of the JSON text `body` to `path`, with `bearer` as its `authorization` where given: the status and the
    /// body as text. `Err` when no answer came back, or the body isn't UTF-8. The shape of the providers' own
    /// `Transport::post_json`.
    pub fn post_json(
        &mut self,
        path: &str,
        body: &str,
        bearer: Option<&Secret>,
    ) -> Result<(u16, String), String> {
        let mut headers = vec![
            Header {
                name: "content-type".to_owned(),
                value: "application/json".to_owned(),
                sensitive: false,
            },
            accept_json(),
        ];
        if let Some(secret) = bearer {
            headers.push(Header {
                name: "authorization".to_owned(),
                value: format!("Bearer {}", secret.expose()),
                sensitive: true,
            });
        }
        let mut request = Request {
            method: Method::Post,
            path: path.to_owned(),
            headers,
            body: body.to_owned(),
        };
        let answer = self.text(&request);
        // The credential header this built is overwritten, as the secret itself is when it is dropped.
        for header in request.headers.iter_mut().filter(|h| h.sensitive) {
            overwrite(&mut header.value);
        }
        answer
    }

    fn text(&mut self, request: &Request) -> Result<(u16, String), String> {
        match self.send(request) {
            Ok(response) => String::from_utf8(response.body)
                .map(|body| (response.status, body))
                .map_err(|_| format!("the answer of {} is not text", self.host)),
            Err(NoAnswer::Unknown) => Err(format!("no answer from {}: unknown", self.host)),
            Err(NoAnswer::Refused) => {
                Err(format!("the platform refused the call to {}", self.host))
            }
        }
    }
}

fn accept_json() -> Header {
    Header {
        name: "accept".to_owned(),
        value: "application/json".to_owned(),
        sensitive: false,
    }
}

/// A provider's outside part: what each of its outside operations does. One instance lives as long as the provider's
/// process, so it may keep what it learnt between requests (never a secret).
pub trait Part {
    /// Called once when the provider's process starts. An error means the release doesn't start.
    fn start(&mut self, setup: &mut Setup<'_>) -> Result<(), String> {
        let _ = setup;
        Ok(())
    }

    /// Carries out `served`'s outside operation with `arguments`, which the sandboxed part computed and which are not
    /// to be trusted. An operation the part doesn't know is [`Reason::UndeclaredOperation`]: the platform checked the
    /// declaration first, so that is a part built for another declaration.
    fn perform(&mut self, served: &mut Served<'_>, arguments: &Map<String, Value>) -> Outcome;
}

/// The runner's start: the part's own.
pub fn start(platform: &mut dyn Platform, part: &mut dyn Part) -> Result<(), String> {
    // The platform is not handed to the part at start: nothing of it answers there (see [`Setup`]).
    let _ = platform;
    part.start(&mut Setup {
        _start: std::marker::PhantomData,
    })
}

/// The runner: one outside request, as JSON, carried out by `part` over `platform`; its outside response, as JSON.
///
/// A request that isn't an outside request is refused as `request_not_allowed`, its transaction and operation echoed as
/// far as they could be read. The platform checks every request before the outside part sees it, so that is a platform
/// that let one through.
pub fn perform(platform: &mut dyn Platform, part: &mut dyn Part, request: &str) -> String {
    let parsed: Value = serde_json::from_str(request).unwrap_or(Value::Null);
    let transaction = parsed["transaction"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let operation = parsed["operation"].as_str().unwrap_or_default().to_owned();
    let outcome = match parsed.get("arguments") {
        Some(Value::Object(arguments)) if !transaction.is_empty() && !operation.is_empty() => {
            let mut served = Served {
                platform,
                transaction: transaction.clone(),
                operation: operation.clone(),
            };
            part.perform(&mut served, arguments)
        }
        _ => Outcome::Refused(Reason::RequestNotAllowed),
    };
    json!({
        "transaction": transaction,
        "operation": operation,
        "outcome": outcome.to_json(),
    })
    .to_string()
}

/// The platform's imports inside a component: the binding's `outside` world.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wasm;

impl Platform for Wasm {
    fn look_up(
        &mut self,
        transaction: &str,
        operation: &str,
        name: &str,
    ) -> Result<String, SecretRefusal> {
        use bindings::rutent::binding::proxy;
        proxy::look_up(transaction, operation, name).map_err(|refusal| match refusal {
            proxy::SecretRefusal::UndeclaredSecret => SecretRefusal::Undeclared,
            proxy::SecretRefusal::NotFound => SecretRefusal::NotFound,
            proxy::SecretRefusal::StoreUnavailable => SecretRefusal::StoreUnavailable,
        })
    }

    fn read(&mut self, key: &str) -> Option<String> {
        bindings::rutent::binding::state::read(key)
    }

    fn get(&mut self, key: &str) -> Option<Entry> {
        bindings::rutent::binding::state::get(key).map(|entry| Entry {
            value: entry.value,
            version: entry.version,
        })
    }

    fn write(&mut self, key: &str, value: &str, expected: Option<u64>) -> Result<u64, WriteError> {
        use bindings::rutent::binding::state;
        state::write(key, value, expected).map_err(|error| match error {
            state::WriteError::Conflict => WriteError::Conflict,
            state::WriteError::OverBound => WriteError::OverBound,
            state::WriteError::Unavailable => WriteError::Unavailable,
            state::WriteError::Unknown => WriteError::Unknown,
        })
    }

    fn call(
        &mut self,
        operation: &str,
        scheme: Scheme,
        host: &str,
        port: u16,
        request: &Request,
    ) -> Result<Response, NoAnswer> {
        use bindings::rutent::binding::egress;
        let request = egress::Request {
            method: match request.method {
                Method::Get => egress::Method::Get,
                Method::Post => egress::Method::Post,
                Method::Put => egress::Method::Put,
                Method::Patch => egress::Method::Patch,
                Method::Delete => egress::Method::Delete,
            },
            path: request.path.clone(),
            headers: request
                .headers
                .iter()
                .map(|h| egress::Header {
                    name: h.name.clone(),
                    value: h.value.clone(),
                    sensitive: h.sensitive,
                })
                .collect(),
            body: request.body.clone(),
        };
        let scheme = match scheme {
            Scheme::Https => egress::Scheme::Https,
            Scheme::Wss => egress::Scheme::Wss,
        };
        match egress::call(operation, scheme, host, port, &request) {
            Ok(response) => Ok(Response {
                status: response.status,
                headers: response
                    .headers
                    .into_iter()
                    .map(|h| (h.name, h.value))
                    .collect(),
                body: response.body,
            }),
            Err(egress::Outcome::Unknown) => Err(NoAnswer::Unknown),
            Err(egress::Outcome::Refused) => Err(NoAnswer::Refused),
        }
    }

    fn now(&mut self) -> Option<String> {
        bindings::rutent::binding::clock::now()
    }

    fn call_module(&mut self, callee: &str, kind: &str) -> CallOutcome {
        use bindings::rutent::binding::modules;
        match modules::call(callee, kind) {
            modules::CallOutcome::Delivered => CallOutcome::Delivered,
            modules::CallOutcome::Unanswered => CallOutcome::Unanswered,
            modules::CallOutcome::Refused => CallOutcome::Refused,
        }
    }
}

/// Makes this crate's component export `$part` (a [`Part`] that is `Default`) as the binding's `outside` world, through
/// the runner. One instance is made when the component is, and lives as long as the provider's process.
#[macro_export]
macro_rules! export_part {
    ($part:ty) => {
        struct __RutentOutsidePart;

        ::std::thread_local! {
            static __RUTENT_OUTSIDE_PART: ::core::cell::RefCell<$part> =
                ::core::cell::RefCell::new(<$part as ::core::default::Default>::default());
        }

        impl $crate::bindings::Guest for __RutentOutsidePart {
            fn start() -> ::core::result::Result<(), ::std::string::String> {
                __RUTENT_OUTSIDE_PART.with(|part| $crate::start(&mut $crate::Wasm, &mut *part.borrow_mut()))
            }

            fn perform(outside_request: ::std::string::String) -> ::std::string::String {
                __RUTENT_OUTSIDE_PART.with(|part| {
                    $crate::perform(&mut $crate::Wasm, &mut *part.borrow_mut(), &outside_request)
                })
            }
        }

        $crate::__export_outside_impl!(__RutentOutsidePart with_types_in $crate::bindings);
    };
}

#[cfg(test)]
mod tests;
