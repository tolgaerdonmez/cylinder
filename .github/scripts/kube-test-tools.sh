#!/usr/bin/env bash
# Match the pinned flake's control-plane version for tests/k8s_apiserver.rs.
set -euo pipefail

bin=$1
version=v1.37.1
case $(uname -m) in
  x86_64) arch=amd64 ;;
  aarch64) arch=arm64 ;;
  *) echo "Unsupported Kubernetes test architecture" >&2; exit 1 ;;
esac
base=https://dl.k8s.io/release/$version/bin/linux/$arch
mkdir -p "$bin"
cd "$bin"

for tool in kube-apiserver kube-controller-manager kubectl; do
  curl --fail --silent --show-error --location --retry 3 --max-time 120 "$base/$tool" --output "$tool"
  checksum=$(curl --fail --silent --show-error --location --retry 3 --max-time 30 "$base/$tool.sha256")
  printf '%s  %s\n' "$checksum" "$tool" | sha256sum --check
  chmod +x "$tool"
done
