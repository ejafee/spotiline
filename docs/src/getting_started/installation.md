# Installation

## Prerequisites

Spotiline is written in Rust. You need Rust 1.88 or later installed.

### Install Rust

**Linux / macOS:**
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

**Windows:**
- Download from [rustup.rs](https://rustup.rs)
- Or use winget: `winget install Rustlang.Rustup`

**Verify installation:**
```bash
rustc --version
cargo --version
```

## Via Cargo (Recommended)

```bash
cargo install spotiline
```

## From Source

```bash
git clone https://github.com/ejafee/spotiline.git
cd spotiline
cargo build --release
# Binary at target/release/spotiline
```

## Pre-compiled Binaries

Download from [GitHub Releases](https://github.com/ejafee/spotiline/releases/latest):

- `spotiline-x86_64-unknown-linux-gnu.tar.gz` (Linux x64)
- `spotiline-aarch64-unknown-linux-gnu.tar.gz` (Linux ARM64)
- `spotiline-x86_64-apple-darwin.tar.gz` (macOS Intel)
- `spotiline-aarch64-apple-darwin.tar.gz` (macOS Apple Silicon)
- `spotiline-x86_64-pc-windows-msvc.zip` (Windows x64)
- `SHA256SUMS.txt` (SHA-256 checksums for verification)

## Verify Installation

```bash
spotiline --version
```
