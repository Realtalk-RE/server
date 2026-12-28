use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use anyhow::ensure;
use regex::Regex;
use scraper::Html;

use super::{Account, Concept, Creator, Entry, Platform, Post};

const TITLE_CHARS: usize = 200;
const TEXT_CHARS: usize = 280;
const CONCEPT_CHARS: usize = 300;
const MAX_ID_CHARS: usize = 500;
const MAX_URL_CHARS: usize = 2048;

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").expect("tag pattern"));

static ON_TOPIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(real estate|brrrr|rents?|rentals?|landlords?|tenants?|house hack\w*|hous(e|es|ing)|home (price|sale|buy|own)\w*|homebuy\w*|homeown\w*|mortgages?|refinanc\w*|refi|duplex\w*|triplex\w*|fourplex\w*|quadplex\w*|multifamily|apartments?|single[- ]family|propert(y|ies)|cash[- ]?flow\w*|cap rates?|dscr|heloc|down payments?|rehabs?|airbnbs?|vrbo|short[- ]term rentals?|mid[- ]term rentals?|flip(s|ping|pers?)?|arv|1031|escrow|equity|adus?|vacanc(y|ies)|lease[sd]?|evictions?|net worth|savings?|frugal\w*|budget(s|ing)?|debt|retire\w*|passive income|side hustles?|financial(ly)? (free|freedom|independen\w+))\b",
    )
    .expect("topic pattern")
});

static PITCH: LazyLock<Regex> = LazyLock::new(|| {
    let phrases = [
        r"(enroll|enrol|register|sign up|apply|join us|order|download)( your \w+| a \w+| my \w+)? (now|today)",
        r"(sign up|register) (for|at|here|below|before)",
        r"(my|our) (\w+ ){0,3}(course|coaching|mentorship|mastermind|academy|boot ?camp|workshop|webinar|training|program|community|newsletter|ebook|book|fund|offering|syndication)",
        r"(coaching|mentorship|mentoring|mastermind) (program|group|call|students?|spots?)",
        r"(master ?class|boot ?camp|mastermind|webinar|free training|live training|online course)(e?s)?",
        r"(join|inside) (my|our|the) (\w+ ){0,2}(course|coaching|mentorship|academy|group|community|waitlist|program|membership)",
        r"(dm|text|message|email|call) (me|us)",
        r#"(comment|type|drop|text|reply with|dm) (the word |me )?["'“‘][^"'”’]{1,30}["'”’]"#,
        r"links? in (my |our |the )?(bio|profile|comments?)",
        r"(book|schedule|grab) (a|your|my) (free |discovery |strategy |consult(ing)? )*(call|consultation|session|spot|seat|ticket)s?",
        r"(giveaway|promo code|coupon code|discount code|use code|early bird|limited time|limited spots|last chance|act now)",
        r"((spots|seats|tickets) (are )?(left|remaining|available|limited|going fast)|(get|grab|buy) (your )?tickets|doors (are )?clos(e|ing)|enrollment (is )?(open|closes))",
        r"(\d+ ?(%|percent|dollars) off|\$[\d,]+ off|save \$?\d+ on|testimonials?|infomercials?|info session|this newsletter|meetups?)",
        r"(sponsored|paid partnership|affiliate links?|our sponsors?|#ad)",
        r"(whatsapp|telegram)",
        r"(accredited investors?|invest with (me|us)|passive investors? wanted|guaranteed (returns?|income|profits?))",
        r"(get rich|quit your (job|9)|financial freedom in|mak(e|es|ing) (me |you )?\$?[\d,]+k? ?(/|a|per) ?(month|week|day)|make you (a millionaire|rich)|passive income secrets?|secret to|no money down|none of your own money|zero down|\$0 down)",
        r"(bitcoin|crypto\w*|nfts?|forex|day trad\w+)",
    ];
    Regex::new(&format!(r"(?i)(^|\W)({})(\W|$)", phrases.join("|"))).expect("pitch pattern")
});

static PLUG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\w\.(com|io|co|net|org)\b").expect("plug pattern"));

static PAID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(#ad\b|#sponsored\b|\bpaid partnership\b)").expect("paid pattern")
});

pub fn validate_concepts(concepts: &[Concept]) -> anyhow::Result<()> {
    let mut ids = HashSet::new();
    for concept in concepts {
        let id = &concept.id;
        ensure!(
            !id.is_empty() && ids.insert(id),
            "concept id {id:?} is empty or repeated"
        );
        ensure!(
            [
                &concept.title,
                &concept.text,
                &concept.book,
                &concept.author
            ]
            .iter()
            .all(|words| !words.trim().is_empty()),
            "concept {id:?} needs a title, text, book and author"
        );
        ensure!(
            concept.text.chars().count() <= CONCEPT_CHARS,
            "concept {id:?} is too long for a card"
        );
        ensure!(
            concept.link.as_ref().is_none_or(|link| {
                !link.label.is_empty() && link.href.starts_with('/') && !link.href.starts_with("//")
            }),
            "concept {id:?} may only link to our own pages"
        );
    }
    Ok(())
}

pub fn validate_creators(creators: &[Creator]) -> anyhow::Result<()> {
    let mut ids = HashSet::new();
    let mut accounts = HashSet::new();
    for creator in creators {
        let id = &creator.id;
        ensure!(
            (1..=80).contains(&id.len())
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "creator id {id:?} must be a short lowercase slug"
        );
        ensure!(
            !creator.name.trim().is_empty(),
            "creator {id:?} needs a name"
        );
        ensure!(ids.insert(id), "creator {id:?} is listed twice");
        ensure!(
            !creator.why.trim().is_empty(),
            "creator {id:?} needs a reason"
        );
        ensure!(
            !creator.accounts.is_empty(),
            "creator {id:?} has no accounts"
        );
        for account in &creator.accounts {
            validate_account(account).map_err(|error| error.context(format!("creator {id:?}")))?;
            ensure!(
                accounts.insert((account.platform, account.handle.to_lowercase())),
                "creator {id:?}: {} account {:?} is listed twice",
                account.platform.as_str(),
                account.handle
            );
        }
    }
    Ok(())
}

fn validate_account(account: &Account) -> anyhow::Result<()> {
    let handle = account.handle.as_str();
    let plain = |extra: &str| {
        !handle.is_empty()
            && handle
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    let valid = match account.platform {
        Platform::Podcast => !handle.is_empty() && handle.chars().all(|c| c.is_ascii_digit()),
        Platform::X => plain("_") && handle.len() <= 15,
        Platform::Instagram => plain("_.") && handle.len() <= 30,
        Platform::Youtube => plain("_-."),
        Platform::Bluesky => plain("-."),
        _ => !handle.trim().is_empty(),
    };
    ensure!(
        valid,
        "{} handle {handle:?} is not valid",
        account.platform.as_str()
    );
    ensure!(
        account.url.starts_with("https://"),
        "{handle:?} needs an https url"
    );
    ensure!(
        account.feed.is_empty() || account.feed.starts_with("https://"),
        "{handle:?} needs an https feed"
    );
    Ok(())
}

pub fn clean_entry(entry: Entry) -> Option<Entry> {
    let id = entry.id.trim().to_string();
    let url = entry.url.trim().to_string();
    let title = plain_text(&entry.title, TITLE_CHARS);
    let text = plain_text(&entry.text, TEXT_CHARS);
    if id.is_empty()
        || id.chars().count() > MAX_ID_CHARS
        || !safe_link(&url)
        || (title.is_empty() && text.is_empty())
    {
        return None;
    }
    let image = entry.image_url.trim();
    Some(Entry {
        id,
        url,
        title,
        text,
        image_url: if safe_link(image) {
            image.to_string()
        } else {
            String::new()
        },
        published_at: entry.published_at,
    })
}

fn safe_link(url: &str) -> bool {
    url.starts_with("https://") && url.chars().count() <= MAX_URL_CHARS
}

pub fn screen(mut entry: Entry, platform: Platform, broad: bool) -> Option<Entry> {
    let titled = !entry.title.is_empty();
    let headline = if titled { &entry.title } else { &entry.text };
    let must_mention = broad || platform.is_personal_stream();
    if PITCH.is_match(headline)
        || PAID.is_match(&entry.text)
        || (titled && PLUG.is_match(headline))
        || (must_mention && !ON_TOPIC.is_match(headline))
    {
        return None;
    }
    if PITCH.is_match(&entry.text) {
        entry.text.clear();
    }
    Some(entry)
}

pub fn spread(posts: Vec<Post>, per_creator: usize, limit: usize) -> Vec<Post> {
    let mut taken: HashMap<String, usize> = HashMap::new();
    let mut said = HashSet::new();
    posts
        .into_iter()
        .filter(|post| {
            let count = taken.entry(post.creator_id.clone()).or_default();
            if *count >= per_creator || !said.insert(same_words(post)) {
                return false;
            }
            *count += 1;
            true
        })
        .take(limit)
        .collect()
}

fn same_words(post: &Post) -> (String, String) {
    let words = if post.entry.title.is_empty() {
        &post.entry.text
    } else {
        &post.entry.title
    };
    let key = words
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let key = if key.is_empty() {
        post.entry.url.clone()
    } else {
        key
    };
    (post.creator_id.clone(), key)
}

pub fn plain_text(value: &str, limit: usize) -> String {
    let unescaped: String = Html::parse_fragment(&TAG.replace_all(value, " ").replace('<', "&lt;"))
        .root_element()
        .text()
        .collect();
    let text = unescaped.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((end, _)) = text.char_indices().nth(limit) else {
        return text;
    };
    let cut = &text[..end];
    let cut = cut
        .rfind(' ')
        .filter(|space| *space > cut.len() / 2)
        .map_or(cut, |space| &cut[..space]);
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};

    use super::*;
    use crate::domain::types::ToolLink;

    fn entry(title: &str, text: &str) -> Entry {
        Entry {
            id: title.to_string(),
            title: title.to_string(),
            text: text.to_string(),
            url: "https://example.com/post".to_string(),
            image_url: String::new(),
            published_at: DateTime::<Utc>::UNIX_EPOCH,
        }
    }

    fn post(creator: &str, platform: Platform, title: &str) -> Post {
        Post {
            platform,
            handle: creator.to_string(),
            creator_id: creator.to_string(),
            entry: entry(title, ""),
        }
    }

    fn creator(id: &str, platform: Platform, handle: &str) -> Creator {
        Creator {
            id: id.to_string(),
            name: id.to_string(),
            why: "Numbers first.".to_string(),
            broad: false,
            accounts: vec![Account {
                platform,
                handle: handle.to_string(),
                url: "https://example.com".to_string(),
                title: String::new(),
                feed: String::new(),
            }],
        }
    }

    #[test]
    fn pitches_never_fit() {
        for words in [
            "Enroll now in my BRRRR course",
            "DM me for this duplex",
            "Why I sold my rentals for Bitcoin",
            "Comment \"DEAL\" and I'll send you the rental calculator",
            "Comment “DEAL” for the rental sheet",
            "New rental breakdown, link in bio",
            "Join my rental mastermind",
            "Book a free strategy call about your first duplex",
            "Use code RENT for 20% off",
            "How to make $10,000 a month with one rental",
            "Buy rentals with none of your own money",
            "Only 3 seats left for the landlord workshop",
            "Rental tips #ad",
            "Passes are up to $1,000 off",
            "Making $10,000/Month with 5 rentals",
            "Rental course testimonial from a student",
        ] {
            for (title, text) in [(words, ""), ("", words)] {
                assert!(
                    screen(entry(title, text), Platform::Youtube, false).is_none(),
                    "{words}"
                );
            }
        }
    }

    #[test]
    fn plain_teaching_fits() {
        for words in [
            "How I ran the numbers on a duplex",
            "Should you buy a rental now or wait?",
            "Off-market deals: how to find them",
            "What I pay my property manager and why",
            "Rents fell 3 percent, offers followed",
            "How to apply for a HELOC",
            "The tenant said “no” to the rent increase",
            "My booking calendar for one short-term rental",
        ] {
            assert!(
                screen(entry(words, ""), Platform::Youtube, false).is_some(),
                "{words}"
            );
        }
    }

    #[test]
    fn concepts_name_their_book_and_stay_on_our_site() {
        let concept = Concept {
            id: "buy-right".to_string(),
            title: "Buy right".to_string(),
            text: "Pay less.".to_string(),
            book: "A Book".to_string(),
            author: "An Author".to_string(),
            link: None,
        };
        assert!(validate_concepts(std::slice::from_ref(&concept)).is_ok());
        assert!(validate_concepts(&[concept.clone(), concept.clone()]).is_err());
        let link = |href: &str| {
            Some(ToolLink {
                label: "Go".to_string(),
                href: href.to_string(),
            })
        };
        for bad in [
            Concept {
                book: " ".to_string(),
                ..concept.clone()
            },
            Concept {
                text: "a".repeat(301),
                ..concept.clone()
            },
            Concept {
                link: link("https://example.com"),
                ..concept.clone()
            },
            Concept {
                link: link("//example.com"),
                ..concept.clone()
            },
        ] {
            assert!(validate_concepts(&[bad]).is_err());
        }
    }

    #[test]
    fn personal_streams_and_broad_creators_must_be_on_topic() {
        let family = entry("", "Great dinner with the family tonight");
        assert!(screen(family.clone(), Platform::X, false).is_none());
        assert!(screen(family.clone(), Platform::Youtube, true).is_none());
        assert!(screen(family, Platform::Youtube, false).is_some());
        let rental = entry("", "Bought a rental with a 1% rent-to-price ratio");
        assert!(screen(rental, Platform::X, true).is_some());
        assert!(screen(entry("", "My current parents"), Platform::X, false).is_none());
        let golf = entry("Play a hole with me! #realestate", "I teach real estate.");
        assert!(screen(golf, Platform::Youtube, true).is_none());
    }

    #[test]
    fn a_good_title_keeps_its_place_but_loses_a_sales_blurb() {
        let video = entry("What a new roof cost me", "Sign up for my rental course");
        let kept = screen(video, Platform::Youtube, false).unwrap();
        assert_eq!(kept.title, "What a new roof cost me");
        assert_eq!(kept.text, "");
        for ad in [
            entry("Get ready for tax season", "#ad Bookkeeping for landlords"),
            entry("Check out Example.com for your rentals", ""),
        ] {
            assert!(screen(ad, Platform::Youtube, false).is_none());
        }
    }

    #[test]
    fn one_creator_cannot_fill_the_feed_or_repeat_an_episode() {
        let posts = vec![
            post("a", Platform::Youtube, "Buy right, part 1"),
            post("a", Platform::Podcast, "Buy Right: Part 1!"),
            post("a", Platform::Youtube, "Two"),
            post("a", Platform::Youtube, "Three"),
            post("b", Platform::Youtube, "Two"),
            post("c", Platform::Youtube, "Four"),
        ];
        let kept = spread(posts, 2, 3);
        let titles: Vec<_> = kept
            .iter()
            .map(|post| (post.creator_id.as_str(), post.entry.title.as_str()))
            .collect();
        assert_eq!(
            titles,
            [("a", "Buy right, part 1"), ("a", "Two"), ("b", "Two")]
        );
    }

    #[test]
    fn entries_are_cleaned_or_dropped() {
        let cleaned = clean_entry(Entry {
            text: format!("<p>Rent &amp; repairs</p> {}", "word ".repeat(200)),
            image_url: "http://example.com/a.jpg".to_string(),
            ..entry(" Title ", "")
        })
        .unwrap();
        assert_eq!(cleaned.title, "Title");
        assert!(cleaned.text.starts_with("Rent & repairs word"));
        assert!(cleaned.text.ends_with("word…"));
        assert_eq!(cleaned.image_url, "");
        assert!(clean_entry(entry("", " ")).is_none());
        let unsafe_link = Entry {
            url: "javascript:alert(1)".to_string(),
            ..entry("Title", "")
        };
        assert!(clean_entry(unsafe_link).is_none());
    }

    #[test]
    fn the_directory_rejects_repeats_and_bad_handles() {
        let ok = creator("a", Platform::X, "someone");
        assert!(validate_creators(std::slice::from_ref(&ok)).is_ok());
        assert!(validate_creators(&[ok.clone(), ok.clone()]).is_err());
        assert!(validate_creators(&[ok, creator("b", Platform::X, "Someone")]).is_err());
        for (platform, handle) in [
            (Platform::X, "a OR from:b"),
            (Platform::Instagram, "a){id}"),
            (Platform::Podcast, "1,2"),
            (Platform::Youtube, ""),
        ] {
            assert!(validate_creators(&[creator("c", platform, handle)]).is_err());
        }
    }
}
