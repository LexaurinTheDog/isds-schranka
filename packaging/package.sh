#!/bin/sh
# Zabalí sestavený program pro vydání: package.sh <target> <binárka> <výstupní složka> 
#   macOS:   isds-schranka-<target>.app.zip (aplikace na dvojklik) a isds-schranka-<target>.tar.gz (samotný program)
#   Linux:   isds-schranka-<target>.tar.gz s programem, souborem .desktop a skriptem nainstalovat.sh
#   Windows: isds-schranka-<target>.zip (dvojklik na isds-schranka.exe otevře okno)
set -eu
target=$1; bin=$2; out=$3; name=${4:-isds-schranka}
here=$(cd "$(dirname "$0")" && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../Cargo.toml" | head -1)
mkdir -p "$out"; out=$(cd "$out" && pwd)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
case "$target" in
  *-apple-darwin)
    app="$work/$name.app"
    mkdir -p "$app/Contents/MacOS"
    install -m 755 "$bin" "$app/Contents/MacOS/$name"
    sed "s/@VERSION@/$version/g" "$here/$name.Info.plist.in" > "$app/Contents/Info.plist"
    plutil -lint "$app/Contents/Info.plist" >/dev/null
    # Ad-hoc podpis celé aplikace; po pořízení Apple Developer ID se nahradí podpisem Developer ID a notarizací.
    codesign --force --deep --sign - --options runtime "$app"
    codesign --verify --strict "$app"
    ditto -c -k --keepParent "$app" "$out/$name-$target.app.zip"
    install -m 755 "$bin" "$work/$name"
    tar -C "$work" -czf "$out/$name-$target.tar.gz" $name ;;
  *-linux-*)
    d="$work/$name-$target"; mkdir -p "$d"
    install -m 755 "$bin" "$d/$name"
    install -m 644 "$here/$name.desktop" "$d/$name.desktop"
    install -m 755 "$here/nainstalovat.sh" "$d/nainstalovat.sh"
    tar -C "$d" -czf "$out/$name-$target.tar.gz" $name $name.desktop nainstalovat.sh ;;
  *-windows-*)
    cp "$bin" "$work/$name.exe"
    (cd "$work" && 7z a -tzip -bso0 "$out/$name-$target.zip" $name.exe 2>/dev/null || zip -q "$out/$name-$target.zip" $name.exe) ;;
  *) echo "Neznámý cíl $target" >&2; exit 2 ;;
esac
