use std::fmt;

#[derive(Debug, Default)]
pub struct Detail(pub Option<String>);

impl fmt::Display for Detail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(detail) => write!(formatter, ": {detail}"),
            None => Ok(()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ForumError {
    #[error("handle must be 2-30 lowercase letters, digits or underscores{0}")]
    InvalidProfile(Detail),
    #[error("invalid post{0}")]
    InvalidPost(Detail),
    #[error("invalid poll{0}")]
    InvalidPoll(Detail),
    #[error("invalid attachment{0}")]
    InvalidEmbed(Detail),
    #[error("invalid query{0}")]
    InvalidQuery(Detail),
    #[error("you can only change your own content")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("banner must be a JPG, PNG or WebP image under 1 MB")]
    InvalidBanner,
    #[error("you can't follow yourself")]
    SelfFollow,
    #[error("that handle is taken{0}")]
    HandleTaken(Detail),
    #[error("pick a handle before posting")]
    ProfileMissing,
    #[error("this poll has ended")]
    PollClosed,
    #[error("{0:#}")]
    Internal(#[from] anyhow::Error),
}

impl ForumError {
    pub fn invalid_profile(detail: impl Into<String>) -> Self {
        Self::InvalidProfile(Detail(Some(detail.into())))
    }

    pub fn invalid_post(detail: impl Into<String>) -> Self {
        Self::InvalidPost(Detail(Some(detail.into())))
    }

    pub fn invalid_poll(detail: impl Into<String>) -> Self {
        Self::InvalidPoll(Detail(Some(detail.into())))
    }

    pub fn invalid_embed(detail: impl Into<String>) -> Self {
        Self::InvalidEmbed(Detail(Some(detail.into())))
    }

    pub fn invalid_query(detail: impl Into<String>) -> Self {
        Self::InvalidQuery(Detail(Some(detail.into())))
    }
}
