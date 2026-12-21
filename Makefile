# Shortcuts only: plain cargo and npm work without this file.
HOST := $(shell rustc -vV | sed -n 's/^host: //p')
# Any Linux target that Rust supports, e.g. aarch64-unknown-linux-gnu, armv7-unknown-linux-gnueabihf, riscv64gc-unknown-linux-gnu.
TARGET ?= $(HOST)
# Windows programs end in .exe.
EXE = $(if $(findstring windows,$(TARGET)),.exe)
BIN = target/$(TARGET)/release/chattower$(EXE)
# The finished program is copied here, next to this file; for another CPU its name ends in the target.
OUT ?= chattower$(if $(filter-out $(HOST),$(TARGET)),-$(TARGET))$(EXE)
# For another CPU, the C compiler for it (sqlite and ring have C parts), e.g. CROSS=arm-linux-gnueabihf-gcc.
CROSS ?=
CROSS_ENV = $(if $(CROSS),CARGO_TARGET_$(shell echo $(TARGET) | tr a-z- A-Z_)_LINKER=$(CROSS) CC_$(subst -,_,$(TARGET))=$(CROSS))
# A static build needs less memory and runs on any Linux with the same kind of CPU. macOS has no static build.
STATIC = $(CROSS_ENV) $(if $(findstring linux,$(TARGET)),RUSTFLAGS="-C target-feature=+crt-static") cargo build --release --target $(TARGET)

# A plain `make` builds the one executable with the frontend inside.
.DEFAULT_GOAL := embed

.PHONY: help dev dev-api dev-web build embed test test-mysql check mem clean
help:
	@echo "make dev     run the server and the frontend for development"
	@echo "make build   regular build: API only, serve web/dist with nginx or similar"
	@echo "make        one executable with the frontend inside (same as make embed)"
	@echo "make TARGET=riscv64gc-unknown-linux-gnu CROSS=riscv64-linux-gnu-gcc   the same for another CPU"
	@echo "make test    unit tests"
	@echo "make test-mysql  the same, also on a private MariaDB (has to be installed)"
	@echo "make check   formatting-free lint of Rust and TypeScript"
	@echo "make mem     load test; fails above 8 MB or if any chat is lost"
	@echo "make clean   remove build results"

dev:
	$(MAKE) -j2 dev-api dev-web
dev-api:
	cargo run
dev-web: web/node_modules
	cd web && npm run dev

build: web/node_modules
	$(STATIC)
	cd web && npm run build
	cp $(BIN) $(OUT)
	@echo "server: ./$(OUT)  frontend: web/dist"
embed:
	$(STATIC) --features embed
	cp $(BIN) $(OUT)
	@echo "./$(OUT)"

test:
	cargo test
test-mysql:
	python3 tests/mysql.py cargo test
check: web/node_modules
	cargo clippy --all-targets -- -D warnings
	cd web && npm run check
mem: embed
	python3 tests/mem.py $(BIN)

web/node_modules: web/package-lock.json
	cd web && npm ci --no-audit --no-fund
	@touch $@
clean:
	cargo clean
	rm -rf web/dist
