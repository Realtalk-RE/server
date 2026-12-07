use anyhow::Context;
use async_trait::async_trait;
use rt_core::db;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::application::PortfolioStore;
use crate::domain::{Input, Property};

const LIST_SQL: &str = "SELECT id, name, address, city, market, property_type, units, purchase_price,
	current_value, loan_balance, monthly_rent, monthly_mortgage, monthly_expenses, created_at, updated_at,
	purchased_on, value_as_of
			FROM app.portfolio_properties
			WHERE owner_id = $1
			ORDER BY created_at, id";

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
				value_as_of = $17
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
}
