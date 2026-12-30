use chrono::TimeDelta;
use uuid::Uuid;

use super::*;

fn property(property: PropertyEmbed) -> Option<Embed> {
    Some(Embed {
        kind: EMBED_PROPERTY.into(),
        property: Some(property),
        ..Embed::default()
    })
}

fn calculation(calculation: CalculationEmbed) -> Option<Embed> {
    Some(Embed {
        kind: EMBED_CALCULATION.into(),
        calculation: Some(calculation),
        ..Embed::default()
    })
}

fn poll(options: &[&str], duration: TimeDelta) -> Option<NewPoll> {
    Some(NewPoll {
        options: options.iter().map(|option| option.to_string()).collect(),
        duration,
    })
}

fn priced(image: &str) -> PropertyEmbed {
    PropertyEmbed {
        price: 1.0,
        image: image.into(),
        ..PropertyEmbed::default()
    }
}

#[test]
fn validate_new_post_cases() {
    let valid = NewPost {
        category: CATEGORY_SINGLE_FAMILY.into(),
        body: "  Under contract in Mesa.  ".into(),
        ..NewPost::default()
    };
    let with = |change: &dyn Fn(&mut NewPost)| {
        let mut post = valid.clone();
        change(&mut post);
        validate_new_post(&post)
            .map(|_| ())
            .map_err(|error| error.to_string())
    };
    let zero = TimeDelta::zero();
    assert_eq!(with(&|_| {}), Ok(()));
    assert_eq!(
        with(&|p| p.category = "castles".into()),
        Err("invalid post: unknown category \"castles\"".into())
    );
    assert_eq!(
        with(&|p| p.sentiment = "sideways".into()),
        Err("invalid post: unknown sentiment \"sideways\"".into())
    );
    assert_eq!(
        with(&|p| p.body = "   ".into()),
        Err("invalid post: write something, add a poll or attach something".into())
    );
    assert_eq!(
        with(&|p| {
            p.body.clear();
            p.poll = poll(&["Yes", "No"], zero);
        }),
        Ok(())
    );
    assert_eq!(
        with(&|p| p.body = "a".repeat(MAX_BODY_RUNES + 1)),
        Err("invalid post: post is longer than 2000 characters".into())
    );
    assert_eq!(
        with(&|p| p.poll = poll(&["Yes", " "], zero)),
        Err("invalid poll: a poll has 2 to 4 options".into())
    );
    assert_eq!(
        with(&|p| p.poll = poll(&["a", "b", "c", "d", "e"], zero)),
        Err("invalid poll: a poll has 2 to 4 options".into())
    );
    assert_eq!(
        with(&|p| p.poll = poll(&["Yes", "yes"], zero)),
        Err("invalid poll: options must be different".into())
    );
    assert_eq!(
        with(&|p| p.poll = poll(&["Yes", "No"], TimeDelta::days(8))),
        Err("invalid poll: a poll runs from 1 hour to 7 days".into())
    );
    assert_eq!(
        with(&|p| {
            p.poll = poll(&["Yes", "No"], zero);
            p.embed = property(priced(""));
        }),
        Err("invalid post: a post can have a poll or an attachment, not both".into())
    );
    assert_eq!(
        with(&|p| p.embed = Some(Embed {
            kind: "video".into(),
            ..Embed::default()
        })),
        Err("invalid attachment: unknown attachment \"video\"".into())
    );
    assert_eq!(
        with(&|p| p.embed = property(PropertyEmbed {
            specs: "3 bd".into(),
            ..PropertyEmbed::default()
        })),
        Err("invalid attachment: property needs a price".into())
    );
    for image in ["javascript:alert(1)", "//evil.test/x.png"] {
        assert_eq!(
            with(&|p| p.embed = property(priced(image))),
            Err("invalid attachment: property image must be a site path or https URL".into())
        );
    }
    assert_eq!(
        with(&|p| p.embed = property(priced("/design/homes/mesa-ranch.svg"))),
        Ok(())
    );
    assert_eq!(
        with(&|p| p.embed = calculation(CalculationEmbed {
            price: "412500".into(),
            ..CalculationEmbed::default()
        })),
        Err("invalid attachment: rent is required".into())
    );
    assert_eq!(
        with(&|p| p.embed = calculation(CalculationEmbed {
            price: "4e5".into(),
            rent: "2450".into(),
            ..CalculationEmbed::default()
        })),
        Err("invalid attachment: price must be a number".into())
    );
    assert_eq!(
        with(&|p| p.embed = calculation(CalculationEmbed {
            price: "412500".into(),
            down: "25".into(),
            rate: "6.75".into(),
            rent: "2450".into(),
            ..CalculationEmbed::default()
        })),
        Ok(())
    );
    assert_eq!(
        with(&|p| p.thread = vec![String::new(); MAX_THREAD_POSTS + 1]),
        Err("invalid post: a thread can add at most 9 posts".into())
    );
}

fn posted(embed: Option<Embed>) -> Result<(), String> {
    validate_new_post(&NewPost {
        category: CATEGORY_FIXERS.into(),
        embed,
        ..NewPost::default()
    })
    .map(|_| ())
    .map_err(|error| error.to_string())
}

fn calculator(inputs: &[(&str, &str)]) -> Option<Embed> {
    calculation(CalculationEmbed {
        inputs: inputs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        ..CalculationEmbed::default()
    })
}

#[test]
fn any_calculator_can_be_posted_with_its_own_inputs() {
    assert_eq!(
        posted(calculator(&[("calculator", "flip"), ("arv", "310000")])),
        Ok(())
    );
    assert_eq!(
        posted(calculator(&[("arv", "310000"), ("price", "1")])),
        Err("invalid attachment: price is required".into())
    );
    assert_eq!(
        posted(calculator(&[("calculator", "../flip")])),
        Err("invalid attachment: calculation needs its calculator".into())
    );
    assert_eq!(
        posted(calculator(&[("calculator", "flip"), ("a b", "1")])),
        Err("invalid attachment: calculation has an unknown input".into())
    );
    assert_eq!(
        posted(calculator(&[
            ("calculator", "flip"),
            ("note", &"a".repeat(6000))
        ])),
        Err("invalid attachment: calculation is too long".into())
    );
    assert_eq!(
        posted(calculator(&[
            ("calculator", "flip"),
            ("deal_photo", "javascript:alert(1)")
        ])),
        Err("invalid attachment: calculation photo must be a site path or https URL".into())
    );
}

#[test]
fn before_and_after_needs_two_photos() {
    let pair = |before: &str, after: &str| {
        Some(Embed {
            kind: EMBED_BEFORE_AFTER.into(),
            before_after: Some(BeforeAfterEmbed {
                before: before.into(),
                after: after.into(),
            }),
            ..Embed::default()
        })
    };
    let photo = "https://photos.test/a.jpg";
    let rejected = Err(
        "invalid attachment: before and after photos must each be a site path or https URL".into(),
    );
    assert_eq!(posted(pair(photo, photo)), Ok(()));
    assert_eq!(posted(pair(photo, "")), rejected);
    assert_eq!(posted(pair("javascript:alert(1)", photo)), rejected);
    assert_eq!(
        posted(Some(Embed {
            kind: EMBED_BEFORE_AFTER.into(),
            ..Embed::default()
        })),
        Err("invalid attachment: before and after attachment needs its photos".into())
    );
}

#[test]
fn validate_new_post_returns_a_cleaned_copy() {
    let input = NewPost {
        category: CATEGORY_LAND.into(),
        body: "  spaced  ".into(),
        poll: poll(&[" Yes ", "No"], TimeDelta::zero()),
        ..NewPost::default()
    };
    let cleaned = validate_new_post(&input).unwrap();
    let cleaned_poll = cleaned.poll.unwrap();
    assert_eq!(cleaned.body, "spaced");
    assert_eq!(cleaned_poll.options[0], "Yes");
    assert_eq!(cleaned_poll.duration, DEFAULT_POLL_DURATION);
    assert_eq!(input.body, "  spaced  ");
}

#[test]
fn article_posts_query_cases() {
    let article = Uuid::new_v4();
    let cases = [
        ("", 0, 0, ArticleSort::Top, DEFAULT_LIST_LIMIT, 0),
        ("top", 10, 0, ArticleSort::Top, 10, 0),
        ("latest", 10, 20, ArticleSort::Latest, 10, 20),
        ("latest", 5000, 0, ArticleSort::Latest, MAX_LIST_LIMIT, 0),
    ];
    for (sort, limit, offset, want_sort, want_limit, want_offset) in cases {
        assert_eq!(
            validate_article_posts_query(article, sort, limit, offset).unwrap(),
            ArticlePostsQuery {
                article_id: article,
                sort: want_sort,
                limit: want_limit,
                offset: want_offset,
            }
        );
    }
    for (sort, offset) in [("hot", 0), ("", -1), ("", MAX_ARTICLE_OFFSET + 1)] {
        assert!(matches!(
            validate_article_posts_query(article, sort, 0, offset),
            Err(ForumError::InvalidQuery(_))
        ));
    }
}

#[test]
fn handles_come_from_the_email_local_part() {
    let cases = [
        ("Jason.Coawette+news@gmail.com", "jason_coawette"),
        ("dana-doors@example.com", "dana_doors"),
        ("a@example.com", "member"),
        ("", "member"),
        ("__x__y__@example.com", "x_y"),
        ("élodie@example.com", "lodie"),
        (
            "averyveryveryveryverylongemailname.person@example.com",
            "averyveryveryveryverylongemail",
        ),
    ];
    for (email, want) in cases {
        let handle = handle_from_email(email);
        assert_eq!(handle, want);
        assert!(valid_handle(&handle));
    }
}

#[test]
fn default_avatar_tokens() {
    for raw in ["avatar:0", "avatar:7", "avatar:1247", "avatar:+5"] {
        assert!(valid_default_avatar(raw), "{raw}");
    }
    for raw in [
        "",
        "avatar:",
        "avatar:1248",
        "avatar:-1",
        "avatar:007",
        "avatar:x",
        "avatar:12345",
        "Avatar:1",
    ] {
        assert!(!valid_default_avatar(raw), "{raw}");
    }
}

#[test]
fn placeholder_photos() {
    let cases = [
        (
            "https://img.clerk.com/eyJ0eXBlIjoiZGVmYXVsdCIsImlpZCI6Imluc18xIiwicmlkIjoidXNlcl8xIn0",
            true,
        ),
        ("https://img.clerk.com/abc", false),
        ("https://example.com/eyJ0eXBlIjoiZGVmYXVsdCJ9", false),
        ("https://img.clerk.com/eyJ0eXBlIjoicHJveHkifQ", false),
        ("", false),
    ];
    for (raw, want) in cases {
        assert_eq!(is_placeholder_photo(raw), want, "{raw}");
    }
}

#[test]
fn image_urls_follow_the_go_parser() {
    for raw in [
        "https://img.clerk.com/a.png",
        "HTTPS://example.com",
        "https://user@host:80/x?y#z",
        "https://[::1]:8080/x",
        "/site/path",
    ] {
        assert!(valid_image_url(raw), "{raw}");
    }
    for raw in [
        "http://insecure.test/a.png",
        "https:example.com",
        "https:///path",
        "https://exa mple.com",
        "https://host:port",
        "https://a:1:2",
        "https://host/%zz",
        "https://host/a#%z",
        " https://host",
        "data:image/png;base64,AA",
        "//evil.test/x.png",
    ] {
        assert!(!valid_image_url(raw), "{raw}");
    }
}

#[test]
fn profile_input_accepts_default_avatars_in_range() {
    assert!(validate_profile_input(Uuid::new_v4(), "dana", "avatar:300").is_ok());
    assert!(matches!(
        validate_profile_input(Uuid::new_v4(), "dana", "avatar:9999"),
        Err(ForumError::InvalidProfile(_))
    ));
}

#[test]
fn quoting_matches_go() {
    assert_eq!(quote("a\"b\n\u{1}'é"), "\"a\\\"b\\n\\x01'é\"");
}

#[test]
fn embeds_encode_whole_numbers_without_a_fraction() {
    let encoded = serde_json::to_string(&property(PropertyEmbed {
        price: 412500.0,
        rent: 1.5,
        ..PropertyEmbed::default()
    }))
    .unwrap();
    assert!(encoded.contains("\"price\":412500,"));
    assert!(encoded.contains("\"rent\":1.5,"));
    assert!(!encoded.contains("calculation"));
}
