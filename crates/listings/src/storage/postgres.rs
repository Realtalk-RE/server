use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::application::ports::MemberStore;
use crate::domain::links::site_name;
use crate::domain::{Listing, ListingError, ListingRecord, Source};

macro_rules! listing_columns {
    () => {
        "
	SELECT l.id, l.market, l.title, l.address, l.city, l.state, l.zip_code,
	       l.latitude, l.longitude, l.price, l.original_price, l.bedrooms,
	       l.bathrooms::float8, l.square_feet, l.property_type, l.units,
	       l.rent_estimate, l.listing_url, l.image_url, l.created_at,
	       pr.handle, pr.avatar_url, pr.verified, pr.created_at,
	       l.photo_urls
	FROM app.listings l
	JOIN app.profiles pr ON pr.id = l.author_id"
    };
}

pub struct PostgresMemberStore {
    pool: PgPool,
}

impl PostgresMemberStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn read_tx(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        self.pool.begin_with("BEGIN READ ONLY").await
    }

    async fn select_market(&self, market: &str, limit: i64) -> Result<Vec<Listing>, sqlx::Error> {
        let mut tx = self.read_tx().await?;
        let rows = sqlx::query(concat!(
            listing_columns!(),
            "
			WHERE l.market = $1
			ORDER BY l.created_at DESC, l.id DESC
			LIMIT $2"
        ))
        .bind(market)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;
        let listings = rows.iter().map(scan_listing).collect::<Result<_, _>>()?;
        tx.commit().await?;
        Ok(listings)
    }

    async fn select_one(&self, id: Uuid) -> Result<Option<Listing>, sqlx::Error> {
        let mut tx = self.read_tx().await?;
        let row = sqlx::query(concat!(listing_columns!(), " WHERE l.id = $1"))
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        let listing = row.as_ref().map(scan_listing).transpose()?;
        tx.commit().await?;
        Ok(listing)
    }

    async fn insert(&self, record: &ListingRecord) -> Result<bool, sqlx::Error> {
        let listing = &record.listing;
        let mut tx = db::user_tx(&self.pool, record.author_id).await?;
        let has_profile: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app.profiles WHERE id = $1)")
                .bind(record.author_id)
                .fetch_one(&mut *tx)
                .await?;
        if !has_profile {
            return Ok(false);
        }
        sqlx::query(
            "
			INSERT INTO app.listings (
			    id, author_id, market, title, address, city, state, zip_code,
			    latitude, longitude, price, original_price, bedrooms, bathrooms,
			    square_feet, property_type, units, rent_estimate, listing_url, image_url, photo_urls, created_at
			) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22)",
        )
        .bind(record.id)
        .bind(record.author_id)
        .bind(&listing.market)
        .bind(&listing.title)
        .bind(&listing.address)
        .bind(&listing.city)
        .bind(&listing.state)
        .bind(&listing.zip_code)
        .bind(listing.latitude)
        .bind(listing.longitude)
        .bind(int4(listing.price)?)
        .bind(int4(listing.original_price)?)
        .bind(int2(listing.bedrooms)?)
        .bind(listing.bathrooms)
        .bind(int4(listing.square_feet)?)
        .bind(&listing.property_type)
        .bind(int2(listing.units)?)
        .bind(int4(listing.rent_estimate)?)
        .bind(&listing.listing_url)
        .bind(&listing.image_url)
        .bind(&listing.photo_urls)
        .bind(record.created_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn remove(&self, actor: Uuid, id: Uuid) -> Result<u64, sqlx::Error> {
        let mut tx = db::user_tx(&self.pool, actor).await?;
        let deleted = sqlx::query("DELETE FROM app.listings WHERE id = $1 AND author_id = $2")
            .bind(id)
            .bind(actor)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(deleted)
    }
}

fn int4(value: i64) -> Result<i32, sqlx::Error> {
    i32::try_from(value).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

fn int2(value: i64) -> Result<i16, sqlx::Error> {
    i16::try_from(value).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

fn scan_listing(row: &PgRow) -> Result<Listing, sqlx::Error> {
    let member_since: DateTime<Utc> = row.try_get(23)?;
    let mut listing = Listing {
        id: row.try_get::<Uuid, _>(0)?.to_string(),
        source: Source::Member,
        market: row.try_get(1)?,
        title: row.try_get(2)?,
        address: row.try_get(3)?,
        city: row.try_get(4)?,
        state: row.try_get(5)?,
        zip_code: row.try_get(6)?,
        latitude: row.try_get(7)?,
        longitude: row.try_get(8)?,
        price: row.try_get::<i32, _>(9)?.into(),
        original_price: row.try_get::<i32, _>(10)?.into(),
        bedrooms: row.try_get::<i16, _>(11)?.into(),
        bathrooms: row.try_get(12)?,
        square_feet: row.try_get::<i32, _>(13)?.into(),
        property_type: row.try_get(14)?,
        units: row.try_get::<i16, _>(15)?.into(),
        rent_estimate: row.try_get::<i32, _>(16)?.into(),
        listing_url: row.try_get(17)?,
        image_url: row.try_get(18)?,
        listed_at: Some(row.try_get(19)?),
        photo_urls: row.try_get(24)?,
        ..Listing::default()
    };
    listing.listing_site = site_name(&listing.listing_url);
    listing.posted_by.handle = row.try_get(20)?;
    listing.posted_by.avatar_url = row.try_get(21)?;
    listing.posted_by.verified = row.try_get(22)?;
    listing.posted_by.name = format!("@{}", listing.posted_by.handle);
    listing.posted_by.meta = format!("Member since {}", member_since.format("%b %Y"));
    Ok(listing)
}

#[async_trait]
impl MemberStore for PostgresMemberStore {
    async fn list_by_market(&self, market: &str, limit: i64) -> Result<Vec<Listing>, ListingError> {
        Ok(self
            .select_market(market, limit)
            .await
            .context("list listings")?)
    }

    async fn get(&self, id: Uuid) -> Result<Listing, ListingError> {
        self.select_one(id)
            .await
            .context("get listing")?
            .ok_or(ListingError::NotFound)
    }

    async fn create(&self, record: &ListingRecord) -> Result<(), ListingError> {
        if self.insert(record).await.context("create listing")? {
            Ok(())
        } else {
            Err(ListingError::ProfileMissing)
        }
    }

    async fn delete(&self, actor: Uuid, id: Uuid) -> Result<(), ListingError> {
        match self.remove(actor, id).await.context("delete listing")? {
            0 => Err(ListingError::NotFound),
            _ => Ok(()),
        }
    }
}
