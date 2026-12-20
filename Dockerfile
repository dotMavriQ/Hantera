# Hantera 3: one Laravel for Rust binary plus its views and public files, on a small Debian base.
FROM rust:1-slim-trixie AS build
WORKDIR /src
# The machine's own linker settings (clang, mold, target-cpu=native) stay out of the image.
ENV CARGO_HOME=/usr/local/cargo
COPY . .
RUN rm -f .cargo/config.local.toml \
 && cargo build --locked --release --bin hantera \
 && strip target/release/hantera

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tzdata sqlite3 curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home /app hantera
WORKDIR /app
COPY --from=build /src/target/release/hantera /usr/local/bin/hantera
COPY --chown=hantera:hantera public ./public
COPY --chown=hantera:hantera resources ./resources
COPY --chown=hantera:hantera deploy/entrypoint.sh /usr/local/bin/entrypoint
RUN mkdir -p /data storage/app storage/logs && chown -R hantera:hantera /data storage
USER hantera
ENV APP_ENV=production \
    APP_DEBUG=false \
    APP_BASE_PATH=/app \
    LOG_CHANNEL=stderr \
    DATABASE_URL="sqlite:///data/hantera.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000&foreign_keys=on" \
    SESSION_DRIVER=database \
    CACHE_STORE=database \
    QUEUE_CONNECTION=sync \
    SERVER_HOST=0.0.0.0 \
    SERVER_PORT=5150
EXPOSE 5150
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s CMD curl -fsS -o /dev/null http://127.0.0.1:5150/up || exit 1
ENTRYPOINT ["entrypoint"]
CMD ["serve"]
