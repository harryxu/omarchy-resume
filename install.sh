#!/bin/sh
set -eu

os=$(uname -s)
machine=$(uname -m)
case "$os:$machine" in
    Linux:x86_64) arch=amd64 ;;
    Linux:aarch64) arch=arm64 ;;
    *)
        printf 'Unsupported platform: %s %s. This installer supports Linux amd64 and arm64.\n' "$os" "$machine" >&2
        exit 1
        ;;
esac

bin_dir="$HOME/.local/bin"
archive="omarchy-resume-linux-$arch.tar.gz"
url="https://github.com/harryxu/omarchy-resume/releases/latest/download/$archive"

mkdir -p "$bin_dir"
work_dir=$(mktemp -d "$bin_dir/.omarchy-resume-install.XXXXXXXX")
trap 'rm -rf -- "$work_dir"' EXIT

if ! curl -fsSL --retry 3 -o "$work_dir/$archive" "$url"; then
    printf 'Could not download %s from the latest GitHub release.\n' "$archive" >&2
    exit 1
fi

tar -xzf "$work_dir/$archive" -C "$work_dir" -- omarchy-resume omarchy-resume-launcher
for binary in omarchy-resume omarchy-resume-launcher; do
    if [ ! -f "$work_dir/$binary" ] || [ -L "$work_dir/$binary" ] || [ ! -x "$work_dir/$binary" ]; then
        printf 'The release archive does not contain an executable %s.\n' "$binary" >&2
        exit 1
    fi
done

mv -fT -- "$work_dir/omarchy-resume-launcher" "$bin_dir/omarchy-resume-launcher"
mv -fT -- "$work_dir/omarchy-resume" "$bin_dir/omarchy-resume"
"$bin_dir/omarchy-resume" setup
