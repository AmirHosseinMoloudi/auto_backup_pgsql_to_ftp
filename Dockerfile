ARG PG_MAJOR=18

FROM node:24-slim AS frontend-builder

WORKDIR /usr/src/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

FROM rust:1.99-slim-trixie AS builder

WORKDIR /usr/src/app
COPY . .
RUN cargo build --release --locked

FROM postgres:${PG_MAJOR}-trixie

RUN useradd --system --uid 10001 --create-home app

WORKDIR /app
COPY --from=builder /usr/src/app/target/release/auto_backup_pgsql_to_ftp-cli /app/auto_backup_pgsql_to_ftp-cli
COPY --from=builder /usr/src/app/config /app/config
COPY --from=frontend-builder /usr/src/frontend/dist /app/frontend/dist
RUN chown -R app:app /app

USER app
ENV LOCO_ENV=production
EXPOSE 5150

ENTRYPOINT ["/app/auto_backup_pgsql_to_ftp-cli"]
CMD ["scheduler"]
