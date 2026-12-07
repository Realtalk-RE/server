use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, Utc};

use super::image_url::valid_image_url;
use super::{Error, Line, MARKETS, NewManager, NewReview, NewSharedDeal, service_label};

fn clean(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn chars(value: &str) -> usize {
    value.chars().count()
}

fn checked<T>(problem: Option<&'static str>, value: T) -> Result<T, Error> {
    match problem {
        Some(message) => Err(Error::Invalid(message)),
        None => Ok(value),
    }
}

pub fn validate_market(market: &str) -> Result<String, Error> {
    let market = market.trim().to_uppercase();
    if !MARKETS.contains(&market.as_str()) {
        return Err(Error::Invalid(
            "market must be one of the markets RealTalk covers",
        ));
    }
    Ok(market)
}

pub fn validate_manager(input: NewManager) -> Result<NewManager, Error> {
    let input = NewManager {
        market: validate_market(&input.market)?,
        name: clean(&input.name),
        area: clean(&input.area),
        fees: clean(&input.fees),
    };
    let problem = if !(2..=120).contains(&chars(&input.name)) {
        Some("company name must be 2-120 characters")
    } else if chars(&input.area) > 120 {
        Some("area is at most 120 characters")
    } else if chars(&input.fees) > 120 {
        Some("fees are at most 120 characters")
    } else {
        None
    };
    checked(problem, input)
}

pub fn validate_review(mut input: NewReview) -> Result<NewReview, Error> {
    input.body = input.body.trim().to_string();
    let scores = [
        input.pays_on_time,
        input.no_surprise_fees,
        input.answers_fast,
        input.good_tenants,
    ];
    let problem = if scores.iter().any(|score| !(1..=5).contains(score)) {
        Some("every rating is 1 to 5")
    } else if !(1..=1000).contains(&input.doors) {
        Some("doors must be 1-1000")
    } else if !(1..=600).contains(&input.months) {
        Some("months with them must be 1-600")
    } else if !(0..=input.months).contains(&input.late_months) {
        Some("months paid late must be between 0 and months with them")
    } else if chars(&input.body) > 600 {
        Some("a review is at most 600 characters")
    } else {
        None
    };
    checked(problem, input)
}

pub fn validate_zip(zip: &str) -> Result<&str, Error> {
    let zip = zip.trim();
    if zip.len() != 5 || !zip.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Error::Invalid("zip must be 5 digits"));
    }
    Ok(zip)
}

fn parse_day(value: &str) -> Option<NaiveDate> {
    let shaped = value.len() == 10
        && value.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    NaiveDate::from_ymd_opt(
        value[..4].parse().ok()?,
        value[5..7].parse().ok()?,
        value[8..].parse().ok()?,
    )
}

fn two_years_before(now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let year = now.year() - 2;
    let date = NaiveDate::from_ymd_opt(year, now.month(), now.day())
        .or_else(|| NaiveDate::from_ymd_opt(year, 3, 1))?;
    Some(date.and_time(now.time()).and_utc())
}

pub fn validate_price_report<'a>(
    zip: &'a str,
    service_id: &'a str,
    amount: i64,
    paid_on: &str,
    now: DateTime<Utc>,
) -> Result<(&'a str, &'a str, NaiveDate), Error> {
    let zip = validate_zip(zip)?;
    let service_id = service_id.trim();
    if service_label(service_id).is_empty() {
        return Err(Error::Invalid("unknown service"));
    }
    if !(0..=1_000_000).contains(&amount) {
        return Err(Error::Invalid("amount must be $0-$1,000,000"));
    }
    let day = parse_day(paid_on.trim())
        .ok_or(Error::Invalid("paid on must be a date like 2026-11-02"))?;
    let midnight = day.and_time(NaiveTime::MIN).and_utc();
    if midnight > now {
        return Err(Error::Invalid("paid on can't be in the future"));
    }
    if two_years_before(now).is_some_and(|oldest| midnight < oldest) {
        return Err(Error::Invalid("only prices from the last two years count"));
    }
    Ok((zip, service_id, day))
}

fn valid_phone(phone: &str) -> bool {
    let digits = phone.strip_prefix('+').unwrap_or(phone);
    (7..=15).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn validate_shared_deal(input: NewSharedDeal) -> Result<NewSharedDeal, Error> {
    let input = NewSharedDeal {
        sender_name: clean(&input.sender_name),
        statement: clean(&input.statement),
        caption: clean(&input.caption),
        image: input.image.trim().to_string(),
        image_alt: clean(&input.image_alt),
        phone: input.phone.replace([' ', '-', '(', ')', '.'], ""),
        breakdown: input.breakdown,
    };
    let problem = if !(1..=40).contains(&chars(&input.sender_name)) {
        Some("your name must be 1-40 characters")
    } else if !(1..=200).contains(&chars(&input.statement)) {
        Some("the headline must be 1-200 characters")
    } else if chars(&input.caption) > 400 {
        Some("the note is at most 400 characters")
    } else if !input.phone.is_empty() && !valid_phone(&input.phone) {
        Some("phone must be 7-15 digits")
    } else if !input.image.is_empty() && !valid_image_url(&input.image) {
        Some("the image must be a site path or an https link")
    } else if chars(&input.image_alt) > 200 {
        Some("image description is at most 200 characters")
    } else if input.breakdown.len() > 6 {
        Some("at most 6 lines in the breakdown")
    } else {
        None
    };
    let mut input = checked(problem, input)?;
    for line in &mut input.breakdown {
        *line = Line {
            label: clean(&line.label),
            value: clean(&line.value),
        };
        if !(1..=60).contains(&chars(&line.label)) || !(1..=30).contains(&chars(&line.value)) {
            return Err(Error::Invalid(
                "each breakdown line needs a label (up to 60) and a value (up to 30)",
            ));
        }
    }
    Ok(input)
}

pub fn is_share_token(token: &str) -> bool {
    (22..=64).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}
