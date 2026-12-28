FROM rust:1.94-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY db ./db
RUN cargo build --release --locked -p rt-server -p rt-migrate

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=build /src/target/release/server ./
COPY --from=build /src/target/release/migrate ./
COPY --from=build /src/target/release/articles-worker ./
COPY --from=build /src/target/release/article-digest ./
COPY --from=build /src/target/release/creators-worker ./
COPY --from=build /src/target/release/listing-photos-backfill ./
USER nobody
CMD ["./server"]
