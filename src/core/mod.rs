// SPDX-FileCopyrightText: 2026 Kevin Monaghan
// SPDX-License-Identifier: MIT-0

mod comma_separated;
pub(crate) mod control;
mod credentials;
pub(crate) mod decode;
pub(crate) mod error;
pub(crate) mod exact;
pub(crate) mod http;
mod identity;
pub(crate) mod interval;
pub(crate) mod listing;
pub(crate) mod rate;
mod reply_body;
pub(crate) mod request;
mod response_rates;
pub(crate) mod sapi;
pub(crate) mod sapi_error_codes;
pub(crate) mod selection;
pub(crate) mod socket;
mod socket_handshake;
mod socket_uri;
mod time;
mod venue_message;
mod whole;
pub(crate) mod wire;
pub(crate) mod zeroized;

pub(crate) use comma_separated::CommaSeparated;
pub use control::StreamControl;
pub use credentials::{Credentials, Signer};
pub use error::{
    Error, MalformedField, OperationLeg, Outcome, PartialOperation, RateEvidence, RequestAdmission,
    RequestReceipt, Response, ResponseMeta, TransportFailure, VenueFailure,
};
pub(crate) use http::HttpClient;
pub use identity::{Asset, ClientOrderId, RequestId, SensitiveString, StatedIdentity, Symbol};
pub use rate::{
    AccountKey, AccountUsage, BudgetLimits, Budgets, ExitReserve, HoldCause, HoldControl,
    HoldEvent, HoldObserver, HoldSnapshot, HoldToken, LimitSource, PoolEnvironment, PoolKey,
    PoolUsage, VenuePool, WeightPools, WindowUsage,
};
pub(crate) use rate::{Cost, ReceiptRetry, StatedLimit};
pub(crate) use request::{
    ExitRead, Operation, PositionModeControl, ReadStreamControl, RecoveryRead, Request, Security,
    WeightScope,
};
pub(crate) use request::{
    ParameterView, Parameters, parameters, validate_list, validate_parameters,
};
pub(crate) use socket::{Socket, SocketEvent};
pub(crate) use socket_uri::SocketUri;
pub(crate) use time::validate_url;
pub use time::{Clock, SystemClock, TimeUnit};
pub use venue_message::VenueMessage;
pub(crate) use venue_message::fits_in_error;
