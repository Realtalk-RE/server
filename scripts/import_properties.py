#!/usr/bin/env python3
import argparse
import csv
import gzip
import json
import re
import subprocess
import sys
from datetime import date
from urllib.parse import urlparse

COLUMNS = [
    "id", "street", "unit", "city", "state", "zip_code", "latitude", "longitude",
    "parcel_apn", "county_fips", "property_type", "bedrooms", "bathrooms",
    "square_feet", "lot_square_feet", "year_built", "heating_type", "central_air",
    "pool", "garage", "waterfront", "fireplace", "basement", "last_sold_price",
    "last_sold_date",
]
SOURCE_COLUMNS = [
    "id", "street", "unit", "city", "state", "zip", "lat", "lng", "parcel_apn",
    "county_fips", "property_type", "beds", "baths", "sqft", "lot_sqft",
    "year_built", "heating_type", "central_air", "pool", "garage", "waterfront",
    "fireplace", "basement", "last_sold_price", "last_sold_date",
]
BOOLEANS = ["central_air", "pool", "garage", "waterfront", "fireplace", "basement"]
LOCAL_HOSTS = {"localhost", "127.0.0.1", "::1"}
STATE_PATTERN = re.compile(r"^[A-Z]{2}$")
SMALLINT_MAX = 32767
INTEGER_MAX = 2147483647


def whole_number(text, maximum):
    if not text:
        return None
    try:
        value = int(float(text))
    except ValueError:
        return None
    if value < 0 or value > maximum:
        return None
    return value


def decimal_number(text, maximum):
    if not text:
        return None
    try:
        value = float(text)
    except ValueError:
        return None
    if value < 0 or value > maximum:
        return None
    return value


def boolean(text):
    if text == "true":
        return True
    if text == "false":
        return False
    return None


def sold_date(text):
    if not text:
        return None
    try:
        return date.fromisoformat(text).isoformat()
    except ValueError:
        return None


def clean(row):
    state = row["state"].strip().upper()
    if not STATE_PATTERN.match(state):
        return None
    try:
        latitude = float(row["lat"])
        longitude = float(row["lng"])
    except ValueError:
        return None
    if not (-90 <= latitude <= 90 and -180 <= longitude <= 180):
        return None
    if not row["id"] or not row["property_type"]:
        return None
    record = {
        "id": row["id"],
        "street": row["street"],
        "unit": row["unit"],
        "city": row["city"],
        "state": state,
        "zip_code": row["zip"],
        "latitude": latitude,
        "longitude": longitude,
        "parcel_apn": row["parcel_apn"],
        "county_fips": row["county_fips"],
        "property_type": row["property_type"],
        "bedrooms": whole_number(row["beds"], SMALLINT_MAX),
        "bathrooms": decimal_number(row["baths"], 1000),
        "square_feet": whole_number(row["sqft"], INTEGER_MAX),
        "lot_square_feet": whole_number(row["lot_sqft"], INTEGER_MAX),
        "year_built": whole_number(row["year_built"], 3000),
        "heating_type": row["heating_type"],
        "last_sold_price": whole_number(row["last_sold_price"], INTEGER_MAX),
        "last_sold_date": sold_date(row["last_sold_date"]),
    }
    for name in BOOLEANS:
        record[name] = boolean(row[name])
    return record


def copy_value(value):
    if value is None:
        return ""
    if value is True:
        return "t"
    if value is False:
        return "f"
    return value


def tile_feature(record):
    return {
        "type": "Feature",
        "geometry": {
            "type": "Point",
            "coordinates": [record["longitude"], record["latitude"]],
        },
        "properties": {
            "id": record["id"],
            "t": record["property_type"],
            "b": record["bedrooms"],
        },
    }


def assert_local(url):
    host = urlparse(url).hostname
    if host not in LOCAL_HOSTS:
        sys.exit(f"refusing to write to {host}: only localhost is allowed")


def open_database(url, states):
    assert_local(url)
    if states:
        listed = ",".join(f"'{state}'" for state in states)
        subprocess.run(
            ["psql", url, "-v", "ON_ERROR_STOP=1", "-c",
             f"DELETE FROM app.properties WHERE state IN ({listed})"],
            check=True,
        )
    return subprocess.Popen(
        ["psql", url, "-v", "ON_ERROR_STOP=1", "-c",
         f"\\copy app.properties ({','.join(COLUMNS)}) from stdin with (format csv)"],
        stdin=subprocess.PIPE,
        text=True,
    )


def parse_arguments():
    parser = argparse.ArgumentParser()
    parser.add_argument("source")
    parser.add_argument("--state", action="append", default=[])
    parser.add_argument("--limit", type=int, default=0)
    parser.add_argument("--json-out")
    parser.add_argument("--tiles-out")
    parser.add_argument("--database-url")
    return parser.parse_args()


def main():
    arguments = parse_arguments()
    states = {state.upper() for state in arguments.state}
    json_file = open(arguments.json_out, "w") if arguments.json_out else None
    tiles_file = open(arguments.tiles_out, "w") if arguments.tiles_out else None
    database = None
    writer = None
    if arguments.database_url:
        database = open_database(arguments.database_url, sorted(states))
        writer = csv.writer(database.stdin)
    kept = skipped = 0
    with gzip.open(arguments.source, "rt", newline="") as source:
        reader = csv.DictReader(source)
        if reader.fieldnames != SOURCE_COLUMNS:
            sys.exit(f"unexpected columns: {reader.fieldnames}")
        for row in reader:
            if states and row["state"].strip().upper() not in states:
                continue
            record = clean(row)
            if record is None:
                skipped += 1
                continue
            if json_file:
                json_file.write(json.dumps(record, separators=(",", ":")) + "\n")
            if tiles_file:
                tiles_file.write(json.dumps(tile_feature(record), separators=(",", ":")) + "\n")
            if writer:
                writer.writerow([copy_value(record[name]) for name in COLUMNS])
            kept += 1
            if kept % 1000000 == 0:
                print(f"{kept} rows", file=sys.stderr)
            if arguments.limit and kept >= arguments.limit:
                break
    for handle in (json_file, tiles_file):
        if handle:
            handle.close()
    if database:
        database.stdin.close()
        if database.wait() != 0:
            sys.exit("psql copy failed")
    print(f"kept {kept}, skipped {skipped}")


if __name__ == "__main__":
    main()
