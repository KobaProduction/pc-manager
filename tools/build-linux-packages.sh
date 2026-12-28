#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
root=$(pwd -P)
stage=$(mktemp -d "${TMPDIR:-/tmp}/koba-pc-package.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

case "$(uname -m)" in
    x86_64) arch=x86_64; deb_arch=amd64 ;;
    aarch64) arch=aarch64; deb_arch=arm64 ;;
    *) echo "Unsupported Linux architecture" >&2; exit 1 ;;
esac

for tool in cargo python3 dpkg-deb rpmbuild; do
    command -v "$tool" >/dev/null
done

cargo build --locked --release --workspace --exclude pc-manager-android
target=${CARGO_TARGET_DIR:-"$root/target"}
python3 "$root/tools/git-version.py" --source "$root" > "$stage/identity.json"
version=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["identity"]["version"])' "$stage/identity.json")
suffix=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["identity"]["packageSuffix"])' "$stage/identity.json")
rpm_release=$(python3 -c 'import json,sys; p=json.load(open(sys.argv[1]))["identity"]["packageSuffix"]; print("0."+p.rsplit("-",1)[-1] if p else "1")' "$stage/identity.json")
prefix=PCManager
if [ "${PC_MANAGER_CHANNEL:-stable}" = nightly ]; then
    prefix=PCManager-nightly
    rpm_release=0.nightly
    deb_variant=~nightly
fi
artifact="$prefix-$version-$arch$suffix"
payload="$stage/payload"
runtime="$payload/usr/lib/pc-manager"
install -d "$runtime" "$payload/usr/bin" "$payload/usr/share/doc/pc-manager"
for binary in pc-manager pc-manager-core pc-manager-session pc-manager-tray pc-manager-maintenance; do
    install -m755 "$target/release/$binary" "$runtime/$binary"
done
python3 -c 'import json,sys; data=json.load(open(sys.argv[1]))["identity"]; data["runtime"]="rust"; print(json.dumps(data,separators=(",",":")))' \
    "$stage/identity.json" > "$runtime/build-identity.json"
ln -s ../lib/pc-manager/pc-manager "$payload/usr/bin/pc-manager"
install -m755 packaging/linux/start-session packaging/linux/package-lifecycle "$runtime/"
install -Dm644 LICENSE "$payload/usr/share/doc/pc-manager/copyright"
triple=$(rustc -vV | sed -n 's/^host: //p')
cargo metadata --locked --format-version 1 --filter-platform "$triple" > "$stage/cargo-metadata.json"
python3 tools/package-rust-notices.py "$stage/cargo-metadata.json" "$payload/usr/share/doc/pc-manager/third-party-notices.txt"
install -Dm644 packaging/linux/production.koba.PCManager.desktop "$payload/usr/share/applications/production.koba.PCManager.desktop"
install -Dm644 packaging/linux/pc-manager-autostart.desktop "$payload/etc/xdg/autostart/pc-manager.desktop"
install -Dm644 assets/app-icon.svg "$payload/usr/share/icons/hicolor/scalable/apps/production.koba.PCManager.svg"
install -Dm644 packaging/linux/pc-manager-core.service "$payload/usr/lib/systemd/system/pc-manager-core.service"
install -Dm644 packaging/linux/pc-manager-session.service "$payload/usr/lib/systemd/user/pc-manager-session.service"

build_deb() {
    deb="$stage/deb"
    cp -a "$payload" "$deb"
    printf '%s\n' deb > "$deb/usr/lib/pc-manager/package-format"
    install -d "$deb/DEBIAN"
    cat > "$deb/DEBIAN/control" <<EOF
Package: pc-manager
Version: $version${deb_variant:-}${suffix:+~${suffix#-}}
Architecture: $deb_arch
Maintainer: Koba Production
Description: Koba PC Manager
 Native desktop manager, resident user session, tray and system diagnostics.
Section: utils
Priority: optional
Depends: libc6 (>= 2.39), libgcc-s1, libssl3t64, libx11-6, libxcursor1, libxi6, libxrandr2, libxinerama1, libxss1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libegl1, libgl1, systemd, xdg-utils
Recommends: wireplumber, playerctl, pkexec
EOF
    printf '%s\n' '#!/bin/sh' 'set -eu' '[ "$1" != configure ] || /usr/lib/pc-manager/package-lifecycle configure' > "$deb/DEBIAN/postinst"
    printf '%s\n' '#!/bin/sh' 'set -eu' '[ "$1" != remove ] || /usr/lib/pc-manager/package-lifecycle remove' > "$deb/DEBIAN/prerm"
    printf '%s\n' '#!/bin/sh' 'set -eu' '[ ! -d /run/systemd/system ] || systemctl daemon-reload' > "$deb/DEBIAN/postrm"
    chmod 755 "$deb/DEBIAN/postinst" "$deb/DEBIAN/prerm" "$deb/DEBIAN/postrm"
    dpkg-deb --build --root-owner-group "$deb" "$stage/$artifact.deb"
}

build_rpm() {
    top="$stage/rpm"
    mkdir -p "$top/SOURCES"
    printf '%s\n' rpm > "$runtime/package-format"
    install -m644 packaging/linux/pc-manager.spec "$stage/pc-manager.spec"
    rpmbuild -bb --define "_topdir $top" --define "koba_payload $payload" \
        --define "koba_version $version" --define "koba_release $rpm_release" "$stage/pc-manager.spec"
    cp "$top/RPMS/$arch"/pc-manager-*.rpm "$stage/$artifact.rpm"
}

build_deb
build_rpm
install -d "$root/dist"
for extension in deb rpm; do
    package="$root/dist/$artifact.$extension"
    install -m644 "$stage/$artifact.$extension" "$package"
    digest=$(sha256sum "$package")
    python3 -c '
import json, sys
with open(sys.argv[1]) as source:
    identity = json.load(source)["identity"]
identity.update(runtime="rust", packageName=sys.argv[2], artifactSha256=sys.argv[3])
print(json.dumps(identity, separators=(",", ":")))
' "$stage/identity.json" "$artifact" "${digest%% *}" > "$package.identity.json"
    printf '%s\n' "$digest"
done
