use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Context;
use axum::Router;
use rt_auth::{AuthService, ClerkConfig};
use sqlx::PgPool;

use crate::adapters::{ListingPhotoMirror, SharedEditors};
use crate::config::parse_allowed_origins;
use crate::router::{self, RouteGroups};

pub type BackgroundTask = Pin<Box<dyn Future<Output = ()> + Send>>;

pub struct App {
    pub router: Router,
    pub background: Vec<BackgroundTask>,
}

struct Pictures {
    store: Arc<rt_uploads::S3Store>,
    mirror: rt_uploads::ImageMirror,
}

struct Articles {
    store: Arc<rt_articles::PostgresArticleStore>,
    editors: Arc<rt_articles::Editors>,
    pictures: Option<Pictures>,
}

pub fn build(pool: PgPool, auth: Arc<AuthService>, clerk: &ClerkConfig) -> anyhow::Result<App> {
    let origins = parse_allowed_origins(&std::env::var("ALLOWED_ORIGINS").unwrap_or_default())
        .context("CORS configuration")?;
    let directory =
        Arc::new(rt_auth::ClerkEmailDirectory::new(clerk).context("clerk email directory")?);
    let articles = Articles {
        store: Arc::new(rt_articles::PostgresArticleStore::new(pool.clone())),
        editors: Arc::new(rt_articles::Editors::new(
            &rt_articles::ReviewConfig::from_env(),
            Some(directory.clone()),
        )),
        pictures: pictures().context("article picture storage")?,
    };

    let mut groups = RouteGroups {
        open: Router::new(),
        optional_auth: Router::new(),
        required_auth: Router::new(),
    };
    let mut background: Vec<BackgroundTask> = Vec::new();

    let email = Arc::new(rt_notifications::ResendEmailSender::new(
        rt_notifications::Config::from_env().context("resend configuration")?,
    )?);
    mount_payments(
        &mut groups,
        &pool,
        &articles.editors,
        &origins,
        email.clone(),
    )?;
    mount_reminders(
        &mut groups,
        &mut background,
        &pool,
        directory.clone(),
        email,
    );
    mount_articles(&mut groups, &articles);
    mount_community(&mut groups, &pool, directory);
    mount_traffic(&mut groups, &pool, &articles.editors);
    let values = mount_market(&mut groups, &mut background)?;
    mount_property(&mut groups, &pool, &articles, values)?;
    mount_media(&mut groups, &pool)?;
    mount_guides(&mut groups).context("guide downloads")?;

    if let Some(editor) = editor_mcp(clerk, &articles).context("editor mcp")? {
        groups.open = groups.open.merge(editor);
    }

    Ok(App {
        router: router::assemble(groups, auth, pool, &origins),
        background,
    })
}

fn add(target: &mut Router, routes: Router) {
    *target = std::mem::take(target).merge(routes);
}

fn pictures() -> anyhow::Result<Option<Pictures>> {
    match rt_uploads::S3Store::from_env() {
        Ok(store) => {
            let store = Arc::new(store);
            let downloader = Arc::new(rt_uploads::HttpPictureDownloader::new()?);
            Ok(Some(Pictures {
                mirror: rt_uploads::ImageMirror::new(store.clone(), downloader),
                store,
            }))
        }
        Err(error @ rt_uploads::UploadsError::NotConfigured) => {
            tracing::info!(reason = %error, "Article picture uploads disabled");
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn mount_payments(
    groups: &mut RouteGroups,
    pool: &PgPool,
    editors: &Arc<rt_articles::Editors>,
    origins: &[String],
    email: Arc<rt_notifications::ResendEmailSender>,
) -> anyhow::Result<()> {
    let config = rt_payments::Config::from_env().context("stripe configuration")?;
    let stripe = Arc::new(rt_payments::StripeCheckoutSessionCreator::new(&config)?);
    let subscriptions = Arc::new(rt_payments::PostgresSubscriptionStore::new(pool.clone()));
    let ad_service = Arc::new(rt_ads::AdService::new(
        Arc::new(rt_ads::PostgresAdStore::new(pool.clone())),
        stripe.clone(),
    ));
    let payment_service = Arc::new(
        rt_payments::PaymentService::new(
            stripe.clone(),
            stripe.clone(),
            subscriptions.clone(),
            Arc::new(rt_payments::PostgresPurchaseStore::new(pool.clone())),
            Some(email),
            rt_payments::MembershipPricing {
                monthly_price_id: config.membership_monthly_price_id.clone(),
                yearly_price_id: config.membership_yearly_price_id.clone(),
            },
        )
        .with_ad_top_ups(ad_service.clone()),
    );
    let payments = Arc::new(
        rt_payments::HttpHandler::new(payment_service, config.webhook_secret.clone(), origins)
            .with_billing(subscriptions.clone(), stripe.clone(), Some(stripe)),
    );
    let return_origin = payments.clone();
    let ads = Arc::new(rt_ads::HttpHandler::new(
        ad_service,
        Arc::new(SharedEditors(editors.clone())),
        Arc::new(move |headers| return_origin.return_origin(headers)),
    ));
    let house_ads = Arc::new(rt_ads::HouseAdHandler::new(
        rt_ads::HouseAdService::new(Arc::new(rt_ads::PostgresHouseAdStore::new(pool.clone()))),
        Arc::new(SharedEditors(editors.clone())),
    ));
    let preferences = Arc::new(rt_notifications::PreferencesHandler::new(Arc::new(
        rt_notifications::PostgresPreferenceStore::new(pool.clone()),
    )));
    let meter = Arc::new(rt_metering::HttpHandler::new(
        rt_metering::MeterService::new(
            Arc::new(rt_metering::PostgresStore::new(pool.clone())),
            rt_metering::editors_or_members(
                Arc::new(SharedEditors(editors.clone())),
                Arc::new(rt_payments::SubscriptionMembership::new(subscriptions)),
            ),
        ),
    ));

    add(
        &mut groups.open,
        rt_payments::public_routes(payments.clone()),
    );
    add(&mut groups.open, rt_ads::public_routes(ads.clone()));
    add(&mut groups.required_auth, rt_payments::routes(payments));
    add(&mut groups.required_auth, rt_ads::routes(ads));
    add(
        &mut groups.open,
        rt_ads::house_public_routes(house_ads.clone()),
    );
    add(&mut groups.required_auth, rt_ads::house_routes(house_ads));
    add(
        &mut groups.required_auth,
        rt_notifications::routes(preferences),
    );
    add(&mut groups.required_auth, rt_metering::routes(meter));
    Ok(())
}

fn mount_reminders(
    groups: &mut RouteGroups,
    background: &mut Vec<BackgroundTask>,
    pool: &PgPool,
    directory: Arc<rt_auth::ClerkEmailDirectory>,
    email: Arc<rt_notifications::ResendEmailSender>,
) {
    let store = Arc::new(rt_notifications::PostgresReminderStore::new(pool.clone()));
    add(
        &mut groups.required_auth,
        rt_notifications::reminder_routes(Arc::new(rt_notifications::Reminders::new(
            store.clone(),
        ))),
    );
    let site_url = std::env::var("SITE_URL").unwrap_or_default();
    if site_url.trim().is_empty() {
        tracing::warn!("Reminder emails need SITE_URL, which is not set");
        return;
    }
    let mailer = rt_notifications::ReminderMailer::new(store, directory, email, site_url.trim());
    background.push(Box::pin(mailer.run()));
}

fn mount_articles(groups: &mut RouteGroups, articles: &Articles) {
    let mut handler = rt_articles::HttpHandler::new(articles.store.clone());
    handler.enable_review(articles.store.clone(), articles.editors.clone());
    if let Some(pictures) = &articles.pictures {
        handler.enable_pictures(Arc::new(pictures.mirror.clone()));
        handler.enable_article_images(pictures.store.clone());
    }
    let handler = Arc::new(handler);
    add(
        &mut groups.open,
        rt_articles::public_routes(handler.clone()),
    );
    add(&mut groups.required_auth, rt_articles::routes(handler));
}

fn mount_community(
    groups: &mut RouteGroups,
    pool: &PgPool,
    directory: Arc<rt_auth::ClerkEmailDirectory>,
) {
    let forum =
        rt_forums::ForumService::new(Arc::new(rt_forums::PostgresForumStore::new(pool.clone())))
            .with_people(directory);
    let forums = Arc::new(rt_forums::HttpHandler::new(
        Arc::new(forum),
        rt_articles::id_from_slug,
    ));
    let deal_polls = Arc::new(rt_dealpolls::HttpHandler::new(Arc::new(
        rt_dealpolls::Service::new(Arc::new(rt_dealpolls::PostgresStore::new(pool.clone()))),
    )));
    let index_votes = Arc::new(rt_indexvotes::HttpHandler::new(Arc::new(
        rt_indexvotes::IndexVoteService::new(Arc::new(rt_indexvotes::PostgresIndexVoteStore::new(
            pool.clone(),
        ))),
    )));
    let landlord = Arc::new(rt_landlord::HttpHandler::new(Arc::new(
        rt_landlord::Service::new(Arc::new(rt_landlord::PostgresStore::new(pool.clone()))),
    )));
    let wishlist = Arc::new(rt_wishlist::HttpHandler::new(Arc::new(
        rt_wishlist::WishlistService::new(Arc::new(rt_wishlist::PostgresWishlistStore::new(
            pool.clone(),
        ))),
    )));

    let member = Arc::new(rt_member::HttpHandler::new(Arc::new(
        rt_member::MemberService::new(Arc::new(rt_member::PostgresMemberStore::new(pool.clone()))),
    )));

    let squad = Arc::new(rt_squad::HttpHandler::new(Arc::new(
        rt_squad::SquadService::new(Arc::new(rt_squad::PostgresSquadStore::new(pool.clone()))),
    )));

    add(
        &mut groups.open,
        rt_landlord::public_routes(landlord.clone()),
    );

    add(
        &mut groups.optional_auth,
        rt_forums::public_routes(forums.clone()),
    );
    add(
        &mut groups.optional_auth,
        rt_dealpolls::public_routes(deal_polls.clone()),
    );
    add(
        &mut groups.optional_auth,
        rt_indexvotes::public_routes(index_votes.clone()),
    );
    add(
        &mut groups.optional_auth,
        rt_landlord::optional_routes(landlord.clone()),
    );

    add(&mut groups.required_auth, rt_forums::routes(forums));
    add(&mut groups.required_auth, rt_dealpolls::routes(deal_polls));
    add(
        &mut groups.required_auth,
        rt_indexvotes::routes(index_votes),
    );
    add(&mut groups.required_auth, rt_landlord::routes(landlord));
    add(&mut groups.required_auth, rt_wishlist::routes(wishlist));
    add(&mut groups.required_auth, rt_member::routes(member));
    add(&mut groups.required_auth, rt_squad::routes(squad));
}

fn mount_traffic(groups: &mut RouteGroups, pool: &PgPool, editors: &Arc<rt_articles::Editors>) {
    let traffic = Arc::new(rt_traffic::HttpHandler::new(Arc::new(
        rt_traffic::TrafficService::new(
            Arc::new(rt_traffic::PostgresTrafficStore::new(pool.clone())),
            Arc::new(SharedEditors(editors.clone())),
        ),
    )));
    add(&mut groups.optional_auth, rt_traffic::routes(traffic));
}

fn mount_market(
    groups: &mut RouteGroups,
    background: &mut Vec<BackgroundTask>,
) -> anyhow::Result<Arc<rt_market::MarketService>> {
    let rents = Arc::new(rt_market::MarketService::new(Arc::new(
        rt_market::ZillowRentSource::rents(),
    )));
    let values = Arc::new(rt_market::MarketService::new(Arc::new(
        rt_market::ZillowRentSource::values(),
    )));
    for service in [rents.clone(), values.clone()] {
        background.push(Box::pin(async move { service.warm().await }));
    }
    let profiles = Arc::new(rt_market::ProfileService::new(
        rt_market::default_profiles().context("market profiles")?,
        rents.clone(),
        values.clone(),
    ));
    let zips = rt_market::default_zip_points().context("zip centroids")?;
    let zip_rents = Arc::new(rt_market::ZillowRentSource::zip_rents(
        rt_market::zip_filter(&zips),
    ));
    let zip_values = Arc::new(rt_market::ZillowRentSource::zip_values(
        rt_market::zip_filter(&zips),
    ));
    let mut layers = rt_market::LayerService::new(
        zips,
        zip_rents,
        zip_values,
        Arc::new(rt_market::EmbeddedSchools),
    )
    .with_census(Arc::new(rt_market::EmbeddedCensus))
    .with_places(Arc::new(rt_market::EmbeddedPlaces))
    .with_flood(Arc::new(rt_market::FemaFloodSource::new("")));
    let crime_key = std::env::var("FBI_CRIME_API").unwrap_or_default();
    if !crime_key.is_empty() {
        layers = layers.with_crime(Arc::new(rt_market::FbiCrimeSource::new("", &crime_key)));
    }
    let layers = Arc::new(layers);
    background.push(Box::pin(layers.clone().run_crime()));
    background.push(Box::pin(layers.clone().run()));

    add(
        &mut groups.open,
        rt_market::public_routes(
            Arc::new(rt_market::HttpHandler::new(rents)),
            Arc::new(rt_market::LayerHandler::new(layers)),
            Arc::new(rt_market::ProfileHandler::new(profiles)),
        ),
    );
    Ok(values)
}

fn mount_property(
    groups: &mut RouteGroups,
    pool: &PgPool,
    articles: &Articles,
    values: Arc<rt_market::MarketService>,
) -> anyhow::Result<()> {
    let sale = rt_listings::RentCastSource::new(rt_listings::RentCastConfig::from_env())
        .map(|source| Arc::new(source) as Arc<dyn rt_listings::SaleSource>);
    let mut listings = rt_listings::Service::new(
        sale,
        Arc::new(rt_listings::PostgresMemberStore::new(pool.clone())),
    )
    .with_geocoder(Arc::new(rt_listings::CensusGeocoder::new()))
    .with_page_reader(Arc::new(rt_listings::PageReader::new()));
    if let Some(photos) = rt_listings::BridgePhotos::new(rt_listings::BridgeConfig::from_env()) {
        listings = listings.with_photos(Arc::new(photos));
    }
    if let Some(pictures) = &articles.pictures {
        rt_listings::allow_image_hosts([pictures.mirror.public_host()]);
        listings =
            listings.with_photo_mirror(Arc::new(ListingPhotoMirror(pictures.mirror.clone())));
    }
    let listings = Arc::new(rt_listings::HttpHandler::new(Arc::new(listings)));
    let portfolio = Arc::new(rt_portfolio::HttpHandler::new(Arc::new(
        rt_portfolio::Service::new(Arc::new(rt_portfolio::PostgresStore::new(pool.clone())))
            .with_values(values),
    )));

    add(
        &mut groups.open,
        rt_listings::public_routes(listings.clone()),
    );
    add(&mut groups.required_auth, rt_listings::routes(listings));
    add(
        &mut groups.open,
        rt_portfolio::public_routes(portfolio.clone()),
    );
    add(&mut groups.required_auth, rt_portfolio::routes(portfolio));
    let deals = Arc::new(rt_deals::HttpHandler::new(Arc::new(
        rt_deals::Service::new(Arc::new(rt_deals::PostgresStore::new(pool.clone()))),
    )));
    add(&mut groups.required_auth, rt_deals::routes(deals));
    Ok(())
}

fn mount_media(groups: &mut RouteGroups, pool: &PgPool) -> anyhow::Result<()> {
    let geo = Arc::new(rt_geo::HttpHandler::new(Arc::new(rt_geo::GeoService::new(
        Arc::new(rt_geo::BigDataCloudPlaceSource::new()),
    ))));
    let live = Arc::new(rt_live::LiveService::new(
        Arc::new(rt_live::YouTubeVideoSource::new(rt_live::Config::from_env())),
        Arc::new(rt_live::PostgresLiveStore::new(pool.clone())),
    ));
    let podcasts = Arc::new(rt_podcasts::Service::new(
        rt_podcasts::default_shows().context("podcast shows")?,
        Arc::new(rt_podcasts::RssReader::new()),
        Arc::new(rt_podcasts::YouTubePlaylistReader::new(
            &rt_podcasts::youtube_api_key_from_env(),
        )),
        Arc::new(rt_podcasts::PostgresPodcastStore::new(pool.clone())),
    ));

    add(&mut groups.open, rt_geo::public_routes(geo));
    add(
        &mut groups.open,
        rt_live::public_routes(Arc::new(rt_live::HttpHandler::new(live))),
    );
    add(
        &mut groups.open,
        rt_podcasts::public_routes(Arc::new(rt_podcasts::HttpHandler::new(podcasts))),
    );
    let creators = rt_creators::CreatorFeed::new(
        rt_creators::default_creators().context("creator directory")?,
        Arc::new(rt_creators::PostgresPostStore::new(pool.clone())),
    );
    add(
        &mut groups.open,
        rt_creators::public_routes(Arc::new(rt_creators::HttpHandler::new(
            creators,
            rt_creators::default_concepts().context("book concepts")?,
        ))),
    );
    Ok(())
}

fn mount_guides(groups: &mut RouteGroups) -> anyhow::Result<()> {
    let signer = match rt_guides::Config::from_env() {
        Ok(config) => {
            Some(Arc::new(rt_guides::S3LinkSigner::new(&config)) as Arc<dyn rt_guides::LinkSigner>)
        }
        Err(rt_guides::Error::NotConfigured) => {
            tracing::info!("Guide downloads disabled");
            None
        }
        Err(error) => return Err(error.into()),
    };
    let handler = Arc::new(rt_guides::HttpHandler::new(Arc::new(
        rt_guides::GuideService::new(signer),
    )));
    add(&mut groups.open, rt_guides::public_routes(handler));
    Ok(())
}

fn editor_mcp(clerk: &ClerkConfig, articles: &Articles) -> anyhow::Result<Option<Router>> {
    let config = match rt_editormcp::Config::from_env() {
        Ok(config) => config,
        Err(error @ rt_editormcp::ConfigError::NotConfigured) => {
            tracing::info!(reason = %error, "Editor MCP disabled");
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let verifier = Arc::new(rt_auth::ClerkOAuthVerifier::new(clerk)?);
    let mut tools = rt_editormcp::ArticleToolsService::new(
        Arc::new(rt_articles::EditorialService::new(articles.store.clone())),
        &config.site_url,
    );
    match &articles.pictures {
        Some(pictures) => tools = tools.with_pictures(Arc::new(pictures.mirror.clone())),
        None => tracing::info!("Editor MCP pictures need S3 storage, which is not configured"),
    }
    tracing::info!(
        resource = config.resource_url,
        authorization_server = config.authorization_server,
        "Editor MCP enabled"
    );
    Ok(Some(rt_editormcp::routes(Arc::new(
        rt_editormcp::HttpHandler::new(config, tools, verifier, articles.editors.clone()),
    ))))
}
