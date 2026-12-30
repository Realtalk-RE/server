use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, TimeDelta, Utc};
use uuid::Uuid;

use super::{
    ArticlePostsQuery, ArticleSort, BeforeAfterEmbed, CATEGORY_FIXERS, CATEGORY_LAND,
    CATEGORY_MULTIFAMILY, CATEGORY_SHORT_TERM, CATEGORY_SINGLE_FAMILY, CalculationEmbed,
    EMBED_BEFORE_AFTER, EMBED_CALCULATION, EMBED_PROPERTY, Embed, FeedQuery, FollowListQuery,
    ForumError, MAX_SOCIAL_LINK_RUNES, NewPoll, NewPost, PeopleQuery, PollOptionRecord, PollRecord,
    Post, PostEdit, PostRecord, Profile, ProfileTab, PropertyEmbed, REACTION_BEAR, REACTION_BULL,
    REACTION_LIKE, SENTIMENT_DOWN, SENTIMENT_NONE, SENTIMENT_UP, lowercase, quote, url,
    valid_default_avatar,
};

pub const MAX_BODY_RUNES: usize = 2000;
pub const MAX_THREAD_POSTS: usize = 9;
pub const MIN_POLL_OPTIONS: usize = 2;
pub const MAX_POLL_OPTIONS: usize = 4;
pub const MAX_POLL_OPTION_RUNES: usize = 80;
pub const DEFAULT_POLL_DURATION: TimeDelta = TimeDelta::hours(24);
pub const MAX_POLL_DURATION: TimeDelta = TimeDelta::days(7);
pub const MAX_CITY_LABEL_RUNES: usize = 40;
pub const MAX_EMBED_TEXT_RUNES: usize = 300;
pub const MAX_EMBED_URL_LENGTH: usize = 2048;
pub const DEFAULT_LIST_LIMIT: i64 = 30;
pub const MAX_LIST_LIMIT: i64 = 100;
pub const DEFAULT_PEOPLE_LIMIT: i64 = 20;
pub const MAX_PEOPLE_LIMIT: i64 = 50;
pub const MAX_PEOPLE_SEARCH_RUNES: usize = 50;
pub const PEOPLE_ROLES: [&str; 4] = ["agent", "lender", "contractor", "manager"];
pub const PEOPLE_MARKETS: [&str; 5] = ["PHX", "AUS", "DFW", "IND", "LAS"];
pub const MAX_ARTICLE_OFFSET: i64 = 10000;
pub const MAX_EPISODE_ID_LENGTH: usize = 200;
pub const HANDLE_ATTEMPTS: usize = 8;
pub const FALLBACK_HANDLE: &str = "member";

const MIN_HANDLE_LENGTH: usize = 2;
const MAX_HANDLE_LENGTH: usize = 30;
const MAX_CALCULATION_LENGTH: usize = 20;
const MAX_CALCULATION_BYTES: usize = 6000;
const MAX_CALCULATION_KEY_LENGTH: usize = 60;
const CALCULATOR_KEY: &str = "calculator";
const CALCULATION_PHOTO_KEY: &str = "deal_photo";
const MAX_PROPERTY_NUMBER: f64 = 1e10;

fn runes(value: &str) -> usize {
    value.chars().count()
}

pub fn valid_handle(handle: &str) -> bool {
    (MIN_HANDLE_LENGTH..=MAX_HANDLE_LENGTH).contains(&handle.len())
        && handle
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

pub fn clean_handle(handle: &str) -> String {
    let trimmed = handle.trim();
    lowercase(trimmed.strip_prefix('@').unwrap_or(trimmed))
}

pub fn handle_from_email(email: &str) -> String {
    let lowered = lowercase(email.trim());
    let local = lowered.split('@').next().unwrap_or_default();
    let local = local.split('+').next().unwrap_or_default();
    let mut handle = String::new();
    let mut underscore = false;
    for character in local.chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            handle.push(character);
            underscore = false;
        } else if !underscore && !handle.is_empty() {
            handle.push('_');
            underscore = true;
        }
    }
    let mut handle = handle.trim_end_matches('_');
    if handle.len() > MAX_HANDLE_LENGTH {
        handle = handle[..MAX_HANDLE_LENGTH].trim_end_matches('_');
    }
    if handle.len() < MIN_HANDLE_LENGTH {
        return FALLBACK_HANDLE.to_string();
    }
    handle.to_string()
}

pub fn with_suffix(base: &str, digits: &str) -> String {
    let limit = MAX_HANDLE_LENGTH.saturating_sub(digits.len() + 1);
    let base = match base.get(..limit) {
        Some(prefix) if base.len() > limit => prefix.trim_end_matches('_'),
        _ => base,
    };
    format!("{base}_{digits}")
}

pub fn banner_content_type(image: &[u8]) -> Option<&'static str> {
    if image.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if image.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if image.starts_with(b"RIFF") && image.get(8..14) == Some(b"WEBPVP".as_slice()) {
        Some("image/webp")
    } else {
        None
    }
}

pub fn valid_episode_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_EPISODE_ID_LENGTH
        && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub fn episode_of(parent: &Post) -> Option<String> {
    Some(parent.episode_id.clone()).filter(|id| !id.is_empty())
}

pub fn article_of(parent: &Post) -> Option<Uuid> {
    parent.article_id.filter(|id| !id.is_nil())
}

pub fn kept_or_cleaned(
    next: Option<&str>,
    current: String,
    max_runes: usize,
    field: &str,
) -> Result<String, ForumError> {
    let Some(next) = next else {
        return Ok(current);
    };
    let clean = next.split_whitespace().collect::<Vec<_>>().join(" ");
    if runes(&clean) > max_runes {
        return Err(ForumError::invalid_profile(format!(
            "{field} must be {max_runes} characters or fewer"
        )));
    }
    Ok(clean)
}

pub fn kept_or_social_link(
    next: Option<&str>,
    current: String,
    network: &str,
) -> Result<String, ForumError> {
    let Some(next) = next else {
        return Ok(current);
    };
    let link = next.trim();
    if link.is_empty() {
        return Ok(String::new());
    }
    if valid_social_link(network, link) {
        return Ok(link.to_string());
    }
    Err(ForumError::invalid_profile(social_link_message(network)))
}

fn social_link_message(network: &str) -> String {
    match social_hosts(network) {
        Some(domains) => format!(
            "{network} must be an https link on {}",
            domains.join(" or ")
        ),
        None => format!("{network} must be an https URL"),
    }
}

fn social_hosts(network: &str) -> Option<&'static [&'static str]> {
    match network {
        "instagram" => Some(&["instagram.com"]),
        "linkedin" => Some(&["linkedin.com"]),
        "x" => Some(&["x.com", "twitter.com"]),
        "youtube" => Some(&["youtube.com", "youtu.be"]),
        _ => None,
    }
}

fn valid_social_link(network: &str, link: &str) -> bool {
    if runes(link) > MAX_SOCIAL_LINK_RUNES || link.chars().any(char::is_whitespace) {
        return false;
    }
    let Some(parsed) = url::parse(link) else {
        return false;
    };
    if parsed.scheme != "https" || parsed.host.is_empty() {
        return false;
    }
    let authority = link.split_once("//").map_or("", |(_, rest)| rest);
    let authority = authority.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let Ok(host) = String::from_utf8(parsed.host) else {
        return false;
    };
    let host = lowercase(&host);
    if host.contains(':') || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    match social_hosts(network) {
        Some(domains) => domains
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}"))),
        None => host.contains('.'),
    }
}

pub fn validate_profile_input(
    actor: Uuid,
    handle: &str,
    avatar_url: &str,
) -> Result<Profile, ForumError> {
    let handle = clean_handle(handle);
    if !valid_handle(&handle) {
        return Err(ForumError::InvalidProfile(Default::default()));
    }
    let avatar = avatar_url.trim();
    if !avatar.is_empty() && !valid_default_avatar(avatar) && !valid_image_url(avatar) {
        return Err(ForumError::invalid_profile(
            "avatar must be an https URL or a default avatar",
        ));
    }
    Ok(Profile {
        account_id: actor,
        handle,
        avatar_url: avatar.to_string(),
        ..Profile::default()
    })
}

pub fn parse_profile_tab(raw: &str) -> Result<ProfileTab, ForumError> {
    match raw {
        "" | "posts" => Ok(ProfileTab::Posts),
        "replies" => Ok(ProfileTab::Replies),
        "articles" => Ok(ProfileTab::Articles),
        _ => Err(ForumError::invalid_query(format!(
            "unknown profile tab {}",
            quote(raw)
        ))),
    }
}

pub fn validate_feed_query(category: &str, limit: i64) -> Result<FeedQuery, ForumError> {
    let mut query = FeedQuery {
        limit: clamp_limit(limit),
        ..FeedQuery::default()
    };
    if category.is_empty() || category == "all" {
        return Ok(query);
    }
    if !valid_category(category) {
        return Err(ForumError::invalid_query(format!(
            "unknown category {}",
            quote(category)
        )));
    }
    query.category = category.to_string();
    Ok(query)
}

pub fn validate_article_posts_query(
    article_id: Uuid,
    sort: &str,
    limit: i64,
    offset: i64,
) -> Result<ArticlePostsQuery, ForumError> {
    let sort = match sort {
        "" | "top" => ArticleSort::Top,
        "latest" => ArticleSort::Latest,
        _ => {
            return Err(ForumError::invalid_query(format!(
                "unknown sort {}",
                quote(sort)
            )));
        }
    };
    if !(0..=MAX_ARTICLE_OFFSET).contains(&offset) {
        return Err(ForumError::invalid_query(format!(
            "offset must be 0 to {MAX_ARTICLE_OFFSET}"
        )));
    }
    Ok(ArticlePostsQuery {
        article_id,
        sort,
        limit: clamp_limit(limit),
        offset,
    })
}

pub fn clamp_limit(limit: i64) -> i64 {
    if limit <= 0 {
        DEFAULT_LIST_LIMIT
    } else {
        limit.min(MAX_LIST_LIMIT)
    }
}

pub fn clamp_people_limit(limit: i64) -> i64 {
    if limit <= 0 {
        DEFAULT_PEOPLE_LIMIT
    } else {
        limit.min(MAX_PEOPLE_LIMIT)
    }
}

fn check_offset(offset: i64) -> Result<(), ForumError> {
    if (0..=MAX_ARTICLE_OFFSET).contains(&offset) {
        return Ok(());
    }
    Err(ForumError::invalid_query(format!(
        "offset must be 0 to {MAX_ARTICLE_OFFSET}"
    )))
}

fn people_filter(
    name: &str,
    raw: &str,
    allowed: &[&str],
    normalize: fn(&str) -> String,
) -> Result<String, ForumError> {
    let value = normalize(raw.trim());
    if value.is_empty() || allowed.contains(&value.as_str()) {
        return Ok(value);
    }
    Err(ForumError::invalid_query(format!(
        "{name} must be one of {}",
        allowed.join(", ")
    )))
}

pub fn validate_people_query(
    text: &str,
    role: &str,
    market: &str,
    limit: i64,
    offset: i64,
) -> Result<PeopleQuery, ForumError> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if runes(&text) > MAX_PEOPLE_SEARCH_RUNES {
        return Err(ForumError::invalid_query(format!(
            "search is at most {MAX_PEOPLE_SEARCH_RUNES} characters"
        )));
    }
    let role = people_filter("role", role, &PEOPLE_ROLES, str::to_lowercase)?;
    let market = people_filter("market", market, &PEOPLE_MARKETS, str::to_uppercase)?;
    check_offset(offset)?;
    Ok(PeopleQuery {
        text,
        role,
        market,
        limit: clamp_people_limit(limit),
        offset,
    })
}

pub fn validate_follow_list_query(
    handle: &str,
    limit: i64,
    offset: i64,
) -> Result<FollowListQuery, ForumError> {
    let handle = clean_handle(handle);
    if !valid_handle(&handle) {
        return Err(ForumError::NotFound);
    }
    check_offset(offset)?;
    Ok(FollowListQuery {
        handle,
        limit: clamp_people_limit(limit),
        offset,
    })
}

pub fn validate_new_post(input: &NewPost) -> Result<NewPost, ForumError> {
    if !valid_category(&input.category) {
        return Err(ForumError::invalid_post(format!(
            "unknown category {}",
            quote(&input.category)
        )));
    }
    check_sentiment(&input.sentiment)?;
    let city_label = input.city_label.trim();
    if runes(city_label) > MAX_CITY_LABEL_RUNES {
        return Err(ForumError::invalid_post("market label is too long"));
    }
    let body = input.body.trim();
    if runes(body) > MAX_BODY_RUNES {
        return Err(too_long("post"));
    }
    if body.is_empty() && input.poll.is_none() && input.embed.is_none() {
        return Err(ForumError::invalid_post(
            "write something, add a poll or attach something",
        ));
    }
    if input.poll.is_some() && input.embed.is_some() {
        return Err(ForumError::invalid_post(
            "a post can have a poll or an attachment, not both",
        ));
    }
    Ok(NewPost {
        category: input.category.clone(),
        city_label: city_label.to_string(),
        sentiment: input.sentiment.clone(),
        body: body.to_string(),
        embed: input.embed.as_ref().map(validate_embed).transpose()?,
        poll: input.poll.as_ref().map(validate_poll).transpose()?,
        thread: validate_thread(&input.thread)?,
    })
}

fn too_long(subject: &str) -> ForumError {
    ForumError::invalid_post(format!(
        "{subject} is longer than {MAX_BODY_RUNES} characters"
    ))
}

fn check_sentiment(sentiment: &str) -> Result<(), ForumError> {
    if valid_sentiment(sentiment) {
        return Ok(());
    }
    Err(ForumError::invalid_post(format!(
        "unknown sentiment {}",
        quote(sentiment)
    )))
}

pub fn validate_body(body: &str) -> Result<String, ForumError> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(ForumError::invalid_post("write something first"));
    }
    if runes(trimmed) > MAX_BODY_RUNES {
        return Err(too_long("post"));
    }
    Ok(trimmed.to_string())
}

pub fn validate_post_edit(body: &str, sentiment: &str) -> Result<PostEdit, ForumError> {
    let body = validate_body(body)?;
    check_sentiment(sentiment)?;
    Ok(PostEdit {
        body,
        sentiment: sentiment.to_string(),
    })
}

fn validate_thread(thread: &[String]) -> Result<Vec<String>, ForumError> {
    if thread.len() > MAX_THREAD_POSTS {
        return Err(ForumError::invalid_post(format!(
            "a thread can add at most {MAX_THREAD_POSTS} posts"
        )));
    }
    thread
        .iter()
        .map(|body| body.trim())
        .filter(|body| !body.is_empty())
        .map(|body| {
            if runes(body) > MAX_BODY_RUNES {
                Err(too_long("thread post"))
            } else {
                Ok(body.to_string())
            }
        })
        .collect()
}

fn validate_poll(poll: &NewPoll) -> Result<NewPoll, ForumError> {
    let mut options = Vec::new();
    let mut seen = HashSet::new();
    for label in poll.options.iter().map(|option| option.trim()) {
        if label.is_empty() {
            continue;
        }
        if runes(label) > MAX_POLL_OPTION_RUNES {
            return Err(ForumError::invalid_poll(format!(
                "options are at most {MAX_POLL_OPTION_RUNES} characters"
            )));
        }
        if !seen.insert(lowercase(label)) {
            return Err(ForumError::invalid_poll("options must be different"));
        }
        options.push(label.to_string());
    }
    if !(MIN_POLL_OPTIONS..=MAX_POLL_OPTIONS).contains(&options.len()) {
        return Err(ForumError::invalid_poll(format!(
            "a poll has {MIN_POLL_OPTIONS} to {MAX_POLL_OPTIONS} options"
        )));
    }
    let duration = if poll.duration.is_zero() {
        DEFAULT_POLL_DURATION
    } else {
        poll.duration
    };
    if duration < TimeDelta::hours(1) || duration > MAX_POLL_DURATION {
        return Err(ForumError::invalid_poll(
            "a poll runs from 1 hour to 7 days",
        ));
    }
    Ok(NewPoll { options, duration })
}

fn validate_embed(embed: &Embed) -> Result<Embed, ForumError> {
    let only = Embed {
        kind: embed.kind.clone(),
        ..Embed::default()
    };
    match (
        embed.kind.as_str(),
        &embed.property,
        &embed.calculation,
        &embed.before_after,
    ) {
        (EMBED_PROPERTY, Some(property), None, None) => Ok(Embed {
            property: Some(validate_property_embed(property)?),
            ..only
        }),
        (EMBED_PROPERTY, ..) => Err(ForumError::invalid_embed(
            "property attachment needs property details",
        )),
        (EMBED_CALCULATION, None, Some(calculation), None) => Ok(Embed {
            calculation: Some(validate_calculation_embed(calculation)?),
            ..only
        }),
        (EMBED_CALCULATION, ..) => Err(ForumError::invalid_embed(
            "calculation attachment needs its inputs",
        )),
        (EMBED_BEFORE_AFTER, None, None, Some(photos)) => Ok(Embed {
            before_after: Some(validate_before_after_embed(photos)?),
            ..only
        }),
        (EMBED_BEFORE_AFTER, ..) => Err(ForumError::invalid_embed(
            "before and after attachment needs its photos",
        )),
        (unknown, ..) => Err(ForumError::invalid_embed(format!(
            "unknown attachment {}",
            quote(unknown)
        ))),
    }
}

fn validate_before_after_embed(photos: &BeforeAfterEmbed) -> Result<BeforeAfterEmbed, ForumError> {
    if !valid_image_url(&photos.before) || !valid_image_url(&photos.after) {
        return Err(ForumError::invalid_embed(
            "before and after photos must each be a site path or https URL",
        ));
    }
    Ok(photos.clone())
}

fn validate_property_embed(property: &PropertyEmbed) -> Result<PropertyEmbed, ForumError> {
    let texts = [
        &property.listing_id,
        &property.image_alt,
        &property.near,
        &property.specs,
        &property.caption,
        &property.date,
    ];
    if texts.iter().any(|text| runes(text) > MAX_EMBED_TEXT_RUNES) {
        return Err(ForumError::invalid_embed("property text is too long"));
    }
    let numbers = [
        property.price,
        property.original_price,
        property.rent,
        property.costs,
        property.cash_flow,
    ];
    if numbers
        .iter()
        .any(|number| !number.is_finite() || number.abs() > MAX_PROPERTY_NUMBER)
    {
        return Err(ForumError::invalid_embed(
            "property numbers are out of range",
        ));
    }
    if property.price <= 0.0 {
        return Err(ForumError::invalid_embed("property needs a price"));
    }
    if !property.image.is_empty() && !valid_image_url(&property.image) {
        return Err(ForumError::invalid_embed(
            "property image must be a site path or https URL",
        ));
    }
    Ok(PropertyEmbed {
        listing_id: property.listing_id.trim().to_string(),
        specs: property.specs.trim().to_string(),
        ..property.clone()
    })
}

fn validate_calculation_embed(
    calculation: &CalculationEmbed,
) -> Result<CalculationEmbed, ForumError> {
    let calculator = calculation.inputs.get(CALCULATOR_KEY);
    let needs_rent_and_price = calculator.is_none();
    let fields = [
        ("price", &calculation.price, needs_rent_and_price),
        ("down", &calculation.down, false),
        ("rate", &calculation.rate, false),
        ("rent", &calculation.rent, needs_rent_and_price),
        ("tax", &calculation.tax, false),
        ("ins", &calculation.ins, false),
    ];
    for (name, value, required) in fields {
        let not_a_number = || ForumError::invalid_embed(format!("{name} must be a number"));
        let shaped = value.len() <= MAX_CALCULATION_LENGTH
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.');
        if !shaped {
            return Err(not_a_number());
        }
        if value.is_empty() {
            if required {
                return Err(ForumError::invalid_embed(format!("{name} is required")));
            }
            continue;
        }
        value.parse::<f64>().map_err(|_| not_a_number())?;
    }
    validate_calculator_inputs(&calculation.inputs)?;
    Ok(calculation.clone())
}

fn validate_calculator_inputs(inputs: &BTreeMap<String, String>) -> Result<(), ForumError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let is_calculator_name = |name: &String| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if !inputs.get(CALCULATOR_KEY).is_some_and(is_calculator_name) {
        return Err(ForumError::invalid_embed(
            "calculation needs its calculator",
        ));
    }
    let is_input_name = |name: &String| {
        !name.is_empty()
            && name.len() <= MAX_CALCULATION_KEY_LENGTH
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    };
    if !inputs.keys().all(is_input_name) {
        return Err(ForumError::invalid_embed(
            "calculation has an unknown input",
        ));
    }
    let size: usize = inputs
        .iter()
        .map(|(name, value)| name.len() + value.len())
        .sum();
    if size > MAX_CALCULATION_BYTES {
        return Err(ForumError::invalid_embed("calculation is too long"));
    }
    if inputs
        .get(CALCULATION_PHOTO_KEY)
        .is_some_and(|photo| !valid_image_url(photo))
    {
        return Err(ForumError::invalid_embed(
            "calculation photo must be a site path or https URL",
        ));
    }
    Ok(())
}

pub fn valid_image_url(raw: &str) -> bool {
    if raw.len() > MAX_EMBED_URL_LENGTH {
        return false;
    }
    if raw.starts_with('/') && !raw.starts_with("//") {
        return true;
    }
    url::parse(raw).is_some_and(|parsed| parsed.scheme == "https" && !parsed.host.is_empty())
}

pub fn build_post_records(
    actor: Uuid,
    post: &NewPost,
    now: DateTime<Utc>,
    new_id: &dyn Fn() -> Uuid,
) -> (Vec<PostRecord>, Option<PollRecord>) {
    let first = PostRecord {
        id: new_id(),
        author_id: actor,
        category: post.category.clone(),
        city_label: post.city_label.clone(),
        sentiment: post.sentiment.clone(),
        body: post.body.clone(),
        embed: post.embed.clone(),
        created_at: now,
        ..PostRecord::default()
    };
    let first_id = first.id;
    let mut parent_id = first_id;
    let mut records = vec![first];
    for (offset, body) in (1i64..).zip(&post.thread) {
        let record = PostRecord {
            id: new_id(),
            author_id: actor,
            parent_id: Some(parent_id),
            category: post.category.clone(),
            city_label: post.city_label.clone(),
            body: body.clone(),
            created_at: now + TimeDelta::microseconds(offset),
            ..PostRecord::default()
        };
        parent_id = record.id;
        records.push(record);
    }
    let poll = post.poll.as_ref().map(|poll| PollRecord {
        id: new_id(),
        post_id: first_id,
        author_id: actor,
        ends_at: now + poll.duration,
        options: (0i16..)
            .zip(&poll.options)
            .map(|(position, label)| PollOptionRecord {
                id: new_id(),
                position,
                label: label.clone(),
            })
            .collect(),
    });
    (records, poll)
}

pub fn valid_category(category: &str) -> bool {
    [
        CATEGORY_SINGLE_FAMILY,
        CATEGORY_MULTIFAMILY,
        CATEGORY_SHORT_TERM,
        CATEGORY_FIXERS,
        CATEGORY_LAND,
    ]
    .contains(&category)
}

pub fn valid_sentiment(sentiment: &str) -> bool {
    [SENTIMENT_NONE, SENTIMENT_UP, SENTIMENT_DOWN].contains(&sentiment)
}

pub fn valid_reaction_kind(kind: &str) -> bool {
    [REACTION_LIKE, REACTION_BULL, REACTION_BEAR].contains(&kind)
}
