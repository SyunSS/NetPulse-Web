# ====== 阶段1: 编译后端 ======
FROM rust:1.101.0-slim AS backend-builder

WORKDIR /build

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# 先拷贝依赖清单，缓存依赖下载
COPY backend/Cargo.toml backend/Cargo.lock ./
RUN mkdir -p src && echo 'fn main() {}' > src/main.rs && cargo build --release --locked && rm -rf src/

# 源码编译期嵌入 contracts/metrics.json 与 contracts/sqlite/*.sql；
# 后端目录作为 /build 时，include_str 的 ../../../contracts 解析到 /contracts。
COPY contracts/metrics.json /contracts/metrics.json
COPY contracts/sqlite/ /contracts/sqlite/
COPY backend/src ./src
COPY backend/config.toml ./
RUN touch src/main.rs && cargo build --release --locked

# ====== 阶段2: 构建前端 ======
FROM node:24.23.0-slim AS frontend-builder

WORKDIR /build

RUN npm install -g pnpm@12.26.0

COPY frontend/package.json frontend/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile

COPY frontend/ ./
RUN pnpm build

# ====== 阶段3: 运行镜像 ======
FROM debian:trixie-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates chromium fonts-noto-cjk fonts-liberation wget iputils-ping \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY --from=backend-builder /build/target/release/netpulse-web /app/
COPY --from=backend-builder /build/config.toml /app/
COPY --from=frontend-builder /build/dist /app/frontend-dist

RUN mkdir -p /app/data /app/logs /app/config /app/storage /app/data/screenshots /app/data/excel

EXPOSE 3000

CMD ["/app/netpulse-web"]
