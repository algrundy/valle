use crate::data::pgsql::sql;

#[derive(Clone, Copy)]
pub enum Outbox {
    Dispatch,
    Control,
}

impl Outbox {
    pub const ALL: [Self; 2] = [Self::Dispatch, Self::Control];

    pub const fn claim_sql(self) -> &'static str {
        match self {
            Self::Dispatch => sql::CLAIM_DISPATCH_OUTBOX,
            Self::Control => sql::CLAIM_CONTROL_OUTBOX,
        }
    }

    pub const fn published_sql(self) -> &'static str {
        match self {
            Self::Dispatch => sql::MARK_DISPATCH_PUBLISHED,
            Self::Control => sql::MARK_CONTROL_PUBLISHED,
        }
    }

    pub const fn release_sql(self) -> &'static str {
        match self {
            Self::Dispatch => sql::RELEASE_DISPATCH_CLAIM,
            Self::Control => sql::RELEASE_CONTROL_CLAIM,
        }
    }
}
