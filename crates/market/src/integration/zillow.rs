use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use axum::body::Bytes;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use tokio::sync::mpsc;

use crate::application::RentSource;
use crate::domain::{Point, RegionSeries};

const ZORI_URL: &str = "https://files.zillowstatic.com/research/public_csvs/zori/Metro_zori_uc_sfrcondomfr_sm_month.csv";
const ZHVI_URL: &str = "https://files.zillowstatic.com/research/public_csvs/zhvi/Metro_zhvi_uc_sfrcondo_tier_0.33_0.67_sm_sa_month.csv";
const ZIP_ZORI_URL: &str =
    "https://files.zillowstatic.com/research/public_csvs/zori/Zip_zori_uc_sfrcondomfr_sm_month.csv";
const ZIP_ZHVI_URL: &str = "https://files.zillowstatic.com/research/public_csvs/zhvi/Zip_zhvi_uc_sfrcondo_tier_0.33_0.67_sm_sa_month.csv";
const MAX_METRO_BYTES: usize = 32 << 20;
const MAX_ZIP_BYTES: usize = 512 << 20;
const ZIP_MONTHS_KEPT: usize = 13;

type RegionFilter = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub struct ZillowRentSource {
    url: String,
    client: reqwest::Client,
    max_bytes: usize,
    keep: Option<RegionFilter>,
    last_n: usize,
}

impl ZillowRentSource {
    fn metro(url: &str) -> Self {
        Self {
            url: url.to_string(),
            client: super::client(Duration::from_secs(30)),
            max_bytes: MAX_METRO_BYTES,
            keep: None,
            last_n: 0,
        }
    }

    fn zip(url: &str, timeout: Duration, keep: RegionFilter) -> Self {
        Self {
            url: url.to_string(),
            client: super::client(timeout),
            max_bytes: MAX_ZIP_BYTES,
            keep: Some(keep),
            last_n: ZIP_MONTHS_KEPT,
        }
    }

    pub fn rents() -> Self {
        Self::metro(ZORI_URL)
    }

    pub fn values() -> Self {
        Self::metro(ZHVI_URL)
    }

    pub fn zip_rents(keep: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self::zip(ZIP_ZORI_URL, Duration::from_secs(2 * 60), Arc::new(keep))
    }

    pub fn zip_values(keep: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self::zip(ZIP_ZHVI_URL, Duration::from_secs(5 * 60), Arc::new(keep))
    }

    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }
}

struct ChannelReader {
    chunks: mpsc::Receiver<io::Result<Bytes>>,
    current: Bytes,
}

impl Read for ChannelReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.current.is_empty() {
            match self.chunks.blocking_recv() {
                Some(chunk) => self.current = chunk?,
                None => return Ok(0),
            }
        }
        let count = buffer.len().min(self.current.len());
        buffer[..count].copy_from_slice(&self.current.split_to(count));
        Ok(count)
    }
}

#[async_trait]
impl RentSource for ZillowRentSource {
    async fn metro_rents(&self) -> anyhow::Result<RegionSeries> {
        let mut response = self
            .client
            .get(&self.url)
            .send()
            .await
            .context("download zori")?;
        if response.status() != reqwest::StatusCode::OK {
            bail!("download zori: status {}", response.status().as_u16());
        }
        let (sender, chunks) = mpsc::channel(16);
        let keep = self.keep.clone();
        let last_n = self.last_n;
        let parser = tokio::task::spawn_blocking(move || {
            let reader = ChannelReader {
                chunks,
                current: Bytes::new(),
            };
            parse_wide(reader, keep.as_deref(), last_n)
        });
        let mut remaining = self.max_bytes;
        while remaining > 0 {
            let chunk = match response.chunk().await {
                Ok(Some(mut chunk)) => {
                    chunk.truncate(remaining);
                    remaining -= chunk.len();
                    Ok(chunk)
                }
                Ok(None) => break,
                Err(error) => Err(io::Error::other(error)),
            };
            let failed = chunk.is_err();
            if sender.send(chunk).await.is_err() || failed {
                break;
            }
        }
        drop(sender);
        parser.await.context("read zori")?
    }
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    let bytes = value.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    shaped
        .then(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .flatten()
}

fn month_start(value: &str) -> Option<DateTime<Utc>> {
    let day = parse_date(value)?;
    let first = NaiveDate::from_ymd_opt(day.year(), day.month(), 1)?;
    Some(first.and_hms_opt(0, 0, 0)?.and_utc())
}

pub(super) fn parse_wide(
    reader: impl Read,
    keep: Option<&(dyn Fn(&str) -> bool + Send + Sync)>,
    last_n: usize,
) -> anyhow::Result<RegionSeries> {
    let mut rows = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(reader);
    let mut row = csv::ByteRecord::new();
    if !rows
        .read_byte_record(&mut row)
        .context("read zori header")?
    {
        bail!("read zori header: EOF");
    }
    let header: Vec<String> = row
        .iter()
        .map(|field| String::from_utf8_lossy(field).into_owned())
        .collect();
    let first = (3..header.len())
        .find(|&index| parse_date(&header[index]).is_some())
        .filter(|_| header[2] == "RegionName")
        .ok_or_else(|| anyhow!("read zori header: unexpected columns"))?;
    let mut months = Vec::with_capacity(header.len() - first);
    for name in &header[first..] {
        months.push(month_start(name).ok_or_else(|| anyhow!("read zori month {name:?}"))?);
    }
    let start = if last_n > 0 && header.len() > first + last_n {
        header.len() - last_n
    } else {
        first
    };

    let mut result = HashMap::new();
    while rows.read_byte_record(&mut row).context("read zori row")? {
        let Some(region) = row.get(2).map(String::from_utf8_lossy) else {
            continue;
        };
        if keep.is_some_and(|keep| !keep(&region)) {
            continue;
        }
        let mut points: Vec<Point> = row
            .iter()
            .skip(start)
            .zip(&months[start - first..])
            .filter_map(|(cell, &month)| {
                let value = std::str::from_utf8(cell).ok()?.parse().ok()?;
                Some(Point { month, value })
            })
            .collect();
        points.sort_by_key(|point| point.month);
        result.insert(region.into_owned(), points);
    }
    Ok(result)
}
