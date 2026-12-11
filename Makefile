.PHONY: deps migrate setup frontend-build test e2e check web backup-now status up down

deps:
	docker compose up -d --wait postgres ftp

migrate:
	cargo loco db migrate

frontend-build:
	cd frontend && npm ci && npm run typecheck && npm run build

setup: deps frontend-build migrate

test: deps frontend-build
	cargo test --locked

e2e: deps frontend-build
	cargo build --locked
	cd frontend && npm run test:e2e

check:
	cargo fmt --all -- --check
	cargo clippy --locked --all-targets --all-features -- -D warnings -W clippy::pedantic -W clippy::nursery -W rust-2018-idioms
	$(MAKE) test
	$(MAKE) e2e

web: frontend-build
	cargo loco start

backup-now:
	cargo loco task backup_postgres

status:
	cargo loco task backup_status

up:
	docker compose up --build -d

down:
	docker compose down
