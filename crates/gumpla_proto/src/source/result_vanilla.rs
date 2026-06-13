use rkyv::{Archive, Deserialize, Serialize};
use tonic::Status;

pub type NodeId = u64;

#[derive(Debug, Archive, Serialize, Deserialize, Clone)]
pub struct Meta {
    pub unknown_address: bool,
}

use std::num::ParseIntError;
use std::str::ParseBoolError;

pub type GumbotResult<T> = Result<T, GumbotError>;

#[derive(Debug)]
pub enum GumbotError {
    Io(std::io::Error),
    Parse(std::num::ParseIntError),
    Csv(csv::Error),
    ParseDate(String),
    ParseErrorInt(ParseIntError),
    ParseErrorBool(ParseBoolError),
    NerStatus(Status),
    NerTransport(tonic::transport::Error),
}

impl From<csv::Error> for GumbotError {
    fn from(e: csv::Error) -> Self {
        GumbotError::Csv(e)
    }
}

impl From<ParseIntError> for GumbotError {
    fn from(e: ParseIntError) -> Self {
        GumbotError::ParseErrorInt(e)
    }
}

impl From<ParseBoolError> for GumbotError {
    fn from(e: ParseBoolError) -> Self {
        GumbotError::ParseErrorBool(e)
    }
}

impl std::fmt::Display for GumbotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl std::error::Error for GumbotError {}

impl From<Status> for GumbotError {
    fn from(_value: Status) -> Self {
        todo!()
    }
}

impl From<tonic::transport::Error> for GumbotError {
    fn from(value: tonic::transport::Error) -> Self {
        GumbotError::NerTransport(value)
    }
}
