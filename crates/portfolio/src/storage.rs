use anyhow::Context;
use async_trait::async_trait;
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::PortfolioStore;
use crate::domain::{Input, Location, Property, PublicDoor, PublicTown, TownHome, TownVisibility};

const LIST_SQL: &str = "SELECT id, name, address, city, market, property_type, units, purchase_price,
	current_value, loan_balance, monthly_rent, monthly_mortgage, monthly_expenses, created_at, updated_at,
	purchased_on, value_as_of, is_public, latitude, longitude
			FROM app.portfolio_properties
			WHERE owner_id = $1
			ORDER BY created_at, id";

const PUBLIC_BY_ID_SQL: &str =
    "SELECT p.id, p.name, ''::text AS address, p.city, p.market, p.property_type,
		p.units, p.purchase_price, p.current_value, p.loan_balance, p.monthly_rent, p.monthly_mortgage,
		p.monthly_expenses, p.created_at, p.updated_at, p.purchased_on, p.value_as_of, p.is_public,
		NULL::double precision AS latitude, NULL::double precision AS longitude, a.handle
			FROM app.portfolio_properties p
			JOIN app.profiles a ON a.id = p.owner_id
			WHERE p.id = $1 AND p.is_public";

const PUBLIC_BY_HANDLE_SQL: &str =
    "SELECT p.id, p.name, ''::text AS address, p.city, p.market, p.property_type,
		p.units, p.purchase_price, p.current_value, p.loan_balance, p.monthly_rent, p.monthly_mortgage,
		p.monthly_expenses, p.created_at, p.updated_at, p.purchased_on, p.value_as_of, p.is_public,
		NULL::double precision AS latitude, NULL::double precision AS longitude, a.handle
			FROM app.portfolio_properties p
			JOIN app.profiles a ON a.id = p.owner_id
			WHERE a.handle = $1 AND p.is_public
			ORDER BY p.created_at, p.id
			LIMIT $2";

const SET_PUBLIC_SQL: &str = "
			UPDATE app.portfolio_properties
			SET is_public = $3
			WHERE id = $1 AND owner_id = $2
			RETURNING id";

const SET_LOCATION_SQL: &str = "
			UPDATE app.portfolio_properties
			SET latitude = $3, longitude = $4
			WHERE id = $1 AND owner_id = $2
			RETURNING id";

const TOWN_VISIBILITY_SQL: &str = "SELECT visibility FROM app.town_shares WHERE owner_id = $1";

const SET_TOWN_SQL: &str = "
			INSERT INTO app.town_shares (id, owner_id, visibility, updated_at)
			VALUES ($1, $2, $3, now())
			ON CONFLICT (owner_id) DO UPDATE SET visibility = EXCLUDED.visibility, updated_at = now()";

const CLEAR_TOWN_SQL: &str = "DELETE FROM app.town_shares WHERE owner_id = $1";

const PUBLIC_TOWN_SQL: &str =
    "SELECT s.visibility, p.id, p.name, p.market, p.property_type, p.units,
		p.latitude, p.longitude
			FROM app.town_shares s
			JOIN app.profiles a ON a.id = s.owner_id
			LEFT JOIN app.portfolio_properties p ON p.owner_id = s.owner_id
			WHERE a.handle = $1
			ORDER BY p.created_at, p.id
			LIMIT $2";

const CREATE_SQL: &str = "
			INSERT INTO app.portfolio_properties (id, owner_id, name, address, city, market, property_type,
				units, purchase_price, current_value, loan_balance, monthly_rent, monthly_mortgage,
				monthly_expenses, created_at, updated_at, purchased_on, value_as_of)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)";

const UPDATE_SQL: &str = "
			UPDATE app.portfolio_properties
			SET name = $3, address = $4, city = $5, market = $6, property_type = $7, units = $8,
				purchase_price = $9, current_value = $10, loan_balance = $11, monthly_rent = $12,
				monthly_mortgage = $13, monthly_expenses = $14, updated_at = $15, purchased_on = $16,
				value_as_of = $17,
				latitude = CASE WHEN address = $4 AND city = $5 THEN latitude END,
				longitude = CASE WHEN address = $4 AND city = $5 THEN longitude END
			WHERE id = $1 AND owner_id = $2
			RETURNING created_at";

const DELETE_SQL: &str = "DELETE FROM app.portfolio_properties WHERE id = $1 AND owner_id = $2";

pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn select(&self, owner: Uuid) -> anyhow::Result<Vec<Property>> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let rows = sqlx::query(LIST_SQL)
            .bind(owner)
            .fetch_all(&mut *tx)
            .await?;
        let properties = rows.iter().map(property).collect::<Result<_, _>>()?;
        tx.commit().await?;
        Ok(properties)
    }

    async fn insert(&self, owner: Uuid, property: &Property) -> anyhow::Result<()> {
        let input = &property.input;
        let mut tx = db::user_tx(&self.pool, owner).await?;
        sqlx::query(CREATE_SQL)
            .bind(property.id)
            .bind(owner)
            .bind(&input.name)
            .bind(&input.address)
            .bind(&input.city)
            .bind(&input.market)
            .bind(&input.property_type)
            .bind(i16::try_from(input.units)?)
            .bind(i32::try_from(input.purchase_price)?)
            .bind(i32::try_from(input.current_value)?)
            .bind(i32::try_from(input.loan_balance)?)
            .bind(i32::try_from(input.monthly_rent)?)
            .bind(i32::try_from(input.monthly_mortgage)?)
            .bind(i32::try_from(input.monthly_expenses)?)
            .bind(property.created_at)
            .bind(property.updated_at)
            .bind(input.purchased_on)
            .bind(property.value_as_of)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn change(&self, owner: Uuid, property: &Property) -> anyhow::Result<bool> {
        let input = &property.input;
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let row = sqlx::query(UPDATE_SQL)
            .bind(property.id)
            .bind(owner)
            .bind(&input.name)
            .bind(&input.address)
            .bind(&input.city)
            .bind(&input.market)
            .bind(&input.property_type)
            .bind(i16::try_from(input.units)?)
            .bind(i32::try_from(input.purchase_price)?)
            .bind(i32::try_from(input.current_value)?)
            .bind(i32::try_from(input.loan_balance)?)
            .bind(i32::try_from(input.monthly_rent)?)
            .bind(i32::try_from(input.monthly_mortgage)?)
            .bind(i32::try_from(input.monthly_expenses)?)
            .bind(property.updated_at)
            .bind(input.purchased_on)
            .bind(property.value_as_of)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(row.is_some())
    }

    async fn remove(&self, owner: Uuid, id: Uuid) -> anyhow::Result<bool> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let result = sqlx::query(DELETE_SQL)
            .bind(id)
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(result.rows_affected() > 0)
    }

    async fn flip_public(&self, owner: Uuid, id: Uuid, public: bool) -> anyhow::Result<bool> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let row = sqlx::query(SET_PUBLIC_SQL)
            .bind(id)
            .bind(owner)
            .bind(public)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(row.is_some())
    }

    async fn flip_location(
        &self,
        owner: Uuid,
        id: Uuid,
        location: Option<Location>,
    ) -> anyhow::Result<bool> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let row = sqlx::query(SET_LOCATION_SQL)
            .bind(id)
            .bind(owner)
            .bind(location.map(|spot| spot.latitude))
            .bind(location.map(|spot| spot.longitude))
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(row.is_some())
    }

    async fn select_town_visibility(&self, owner: Uuid) -> anyhow::Result<Option<TownVisibility>> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        let row = sqlx::query(TOWN_VISIBILITY_SQL)
            .bind(owner)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        row.map(|row| {
            let value: String = row.try_get("visibility")?;
            TownVisibility::parse(&value).map_err(|error| anyhow::anyhow!(error))
        })
        .transpose()
    }

    async fn write_town_visibility(
        &self,
        owner: Uuid,
        visibility: Option<TownVisibility>,
    ) -> anyhow::Result<()> {
        let mut tx = db::user_tx(&self.pool, owner).await?;
        match visibility {
            Some(visibility) => {
                sqlx::query(SET_TOWN_SQL)
                    .bind(Uuid::new_v4())
                    .bind(owner)
                    .bind(visibility.as_str())
                    .execute(&mut *tx)
                    .await?;
            }
            None => {
                sqlx::query(CLEAR_TOWN_SQL)
                    .bind(owner)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    async fn select_public_town(
        &self,
        handle: &str,
        limit: i64,
    ) -> anyhow::Result<Option<PublicTown>> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(PUBLIC_TOWN_SQL)
            .bind(handle)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let visibility = TownVisibility::parse(&first.try_get::<String, _>("visibility")?)
            .map_err(|error| anyhow::anyhow!(error))?;
        let homes = rows
            .iter()
            .filter_map(|row| town_home(row).transpose())
            .collect::<Result<_, _>>()?;
        Ok(Some(PublicTown {
            handle: handle.to_string(),
            visibility,
            homes,
        }))
    }

    async fn select_public_by_id(&self, id: Uuid) -> anyhow::Result<Option<PublicDoor>> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(PUBLIC_BY_ID_SQL)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(row.as_ref().map(public_door).transpose()?)
    }

    async fn select_public_by_handle(
        &self,
        handle: &str,
        limit: i64,
    ) -> anyhow::Result<Vec<PublicDoor>> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query(PUBLIC_BY_HANDLE_SQL)
            .bind(handle)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(rows.iter().map(public_door).collect::<Result<_, _>>()?)
    }
}

fn town_home(row: &PgRow) -> Result<Option<TownHome>, sqlx::Error> {
    let Some(id) = row.try_get::<Option<Uuid>, _>("id")? else {
        return Ok(None);
    };
    let latitude: Option<f64> = row.try_get("latitude")?;
    let longitude: Option<f64> = row.try_get("longitude")?;
    Ok(Some(TownHome {
        id,
        name: row.try_get("name")?,
        market: row.try_get("market")?,
        property_type: row.try_get("property_type")?,
        units: row.try_get::<i16, _>("units")?.into(),
        location: latitude
            .zip(longitude)
            .map(|(latitude, longitude)| Location {
                latitude,
                longitude,
            }),
    }))
}

fn public_door(row: &PgRow) -> Result<PublicDoor, sqlx::Error> {
    Ok(PublicDoor {
        handle: row.try_get("handle")?,
        property: property(row)?,
    })
}

fn property(row: &PgRow) -> Result<Property, sqlx::Error> {
    let dollars = |column: &str| row.try_get::<i32, _>(column).map(i64::from);
    Ok(Property {
        id: row.try_get("id")?,
        input: Input {
            name: row.try_get("name")?,
            address: row.try_get("address")?,
            city: row.try_get("city")?,
            market: row.try_get("market")?,
            property_type: row.try_get("property_type")?,
            units: row.try_get::<i16, _>("units")?.into(),
            purchase_price: dollars("purchase_price")?,
            current_value: dollars("current_value")?,
            loan_balance: dollars("loan_balance")?,
            monthly_rent: dollars("monthly_rent")?,
            monthly_mortgage: dollars("monthly_mortgage")?,
            monthly_expenses: dollars("monthly_expenses")?,
            purchased_on: row.try_get("purchased_on")?,
        },
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        value_as_of: row.try_get("value_as_of")?,
        is_public: row.try_get("is_public")?,
        latitude: row.try_get("latitude")?,
        longitude: row.try_get("longitude")?,
        ..Property::default()
    })
}

#[async_trait]
impl PortfolioStore for PostgresStore {
    async fn list(&self, owner: Uuid) -> anyhow::Result<Vec<Property>> {
        self.select(owner).await.context("list portfolio")
    }

    async fn create(&self, owner: Uuid, property: &Property) -> anyhow::Result<()> {
        self.insert(owner, property)
            .await
            .context("add portfolio property")
    }

    async fn update(&self, owner: Uuid, property: &Property) -> anyhow::Result<bool> {
        self.change(owner, property)
            .await
            .context("edit portfolio property")
    }

    async fn delete(&self, owner: Uuid, id: Uuid) -> anyhow::Result<bool> {
        self.remove(owner, id)
            .await
            .context("remove portfolio property")
    }

    async fn set_public(&self, owner: Uuid, id: Uuid, public: bool) -> anyhow::Result<bool> {
        self.flip_public(owner, id, public)
            .await
            .context("share portfolio property")
    }

    async fn set_location(
        &self,
        owner: Uuid,
        id: Uuid,
        location: Option<Location>,
    ) -> anyhow::Result<bool> {
        self.flip_location(owner, id, location)
            .await
            .context("locate portfolio property")
    }

    async fn town_visibility(&self, owner: Uuid) -> anyhow::Result<Option<TownVisibility>> {
        self.select_town_visibility(owner)
            .await
            .context("read town sharing")
    }

    async fn set_town_visibility(
        &self,
        owner: Uuid,
        visibility: Option<TownVisibility>,
    ) -> anyhow::Result<()> {
        self.write_town_visibility(owner, visibility)
            .await
            .context("change town sharing")
    }

    async fn public_town(&self, handle: &str, limit: i64) -> anyhow::Result<Option<PublicTown>> {
        self.select_public_town(handle, limit)
            .await
            .context("read public town")
    }

    async fn public_by_id(&self, id: Uuid) -> anyhow::Result<Option<PublicDoor>> {
        self.select_public_by_id(id)
            .await
            .context("read public door")
    }

    async fn public_by_handle(&self, handle: &str, limit: i64) -> anyhow::Result<Vec<PublicDoor>> {
        self.select_public_by_handle(handle, limit)
            .await
            .context("list public doors")
    }
}
