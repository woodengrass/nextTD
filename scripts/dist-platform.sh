# Sourced by the build and check entry points.
case "$(uname -s):$(uname -m)" in
  Linux:x86_64)
    DIST_TARGET=x86_64-unknown-linux-musl
    DIST_ARCHIVE=tdnext-linux-x86_64.tar.gz
    ;;
  Darwin:arm64)
    DIST_TARGET=aarch64-apple-darwin
    DIST_ARCHIVE=tdnext-macos-arm64.tar.gz
    ;;
  *)
    echo "supported build hosts are Linux x86-64 and macOS Apple Silicon (this is $(uname -sm))" >&2
    exit 1
    ;;
esac
