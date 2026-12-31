#!/usr/bin/env fish
# Gera dist/MoonLua-Engine-{windows,linux}-x86_64 e os dois arquivos da release, sem os assets do FNF.
# Uso: fish package-release.fish     (num clone do GitHub; precisa do mingw-w64-gcc e do zip)

cd (status dirname); or exit 1
set -l root (pwd)
set -l win dist/MoonLua-Engine-windows-x86_64
set -l lin dist/MoonLua-Engine-linux-x86_64

# Quem tem o executavel le tudo o que esta dentro dele: a chave verdadeira fica so no moonlua-server.
if not string match -q '*"AAAAAAAAAAAAAAAAAAAAAA=="*' (string collect <src/newgrounds/default.json)
    echo "src/newgrounds/default.json nao tem a chave de zeros: nada foi gerado." >&2
    exit 1
end

# Windows
cargo run --release --locked --manifest-path launcher/Cargo.toml -- --package-windows --no-assets; or exit 1

# Linux, com as mesmas regras: sem simbolos e sem os caminhos deste computador.
set -l cargo_home $HOME/.cargo
set -q CARGO_HOME; and set cargo_home $CARGO_HOME
begin
    set -lx CARGO_TARGET_DIR $root/target/linux-release
    set -lx CARGO_PROFILE_RELEASE_STRIP symbols
    set -lx CARGO_ENCODED_RUSTFLAGS (string join \x1f -- "--remap-path-prefix=$HOME=/home" "--remap-path-prefix=$cargo_home=/cargo" "--remap-path-prefix=$root=/moonlua")
    set -lx CFLAGS "-ffile-prefix-map=$HOME=/home"
    cargo build --release --locked --features wgpu-backend --bin moonlua-engine; or exit 1
    cargo build --release --locked --manifest-path launcher/Cargo.toml; or exit 1
end

test -d $lin; and rm -r $lin
mkdir -p $lin/assets $lin/mods; or exit 1
set -l bin target/linux-release/release
install -m755 $bin/moonlua-engine $bin/moonlua-launcher $lin/; or exit 1
install -m644 mods/README.md $lin/mods/; or exit 1
# Ajustes de mods que vao com a engine: sem eles, um mod da Codename nao tem os menus nem as mecanicas daqui.
cp -r packaging/overlays $lin/; or exit 1
# As traducoes dos dialogos dos mods (Options > Idioma > Dialogos).
cp -r translations $lin/; or exit 1
install -m644 launcher/assets/icon.png $lin/moonlua.png; or exit 1
string replace -a moonlua-engine.exe moonlua-engine <$win/launcher.toml | string replace 'install_target = "windows"' 'install_target = "linux"' >$lin/launcher.toml
function script
    printf '#!/bin/sh\ncd "$(dirname "$0")" || exit 1\nexec "$PWD/%s" %s"$@"\n' $argv[2] $argv[3] >$argv[1]
    chmod 755 $argv[1]
end
script $lin/moonlua.sh moonlua-engine ''
script $lin/moonlua-select.sh moonlua-engine '--select '
script $lin/moonlua-launcher.sh moonlua-launcher ''

for exe in $lin/moonlua-engine $lin/moonlua-launcher
    if grep -aqF "$HOME/" $exe
        echo "$exe tem o caminho da sua pasta pessoal: nada foi compactado." >&2
        exit 1
    end
end
pushd $lin
find . -type f ! -name SHA256SUMS.txt -printf '%P\0' | sort -z | xargs -0 sha256sum >SHA256SUMS.txt
popd

cd dist; or exit 1
rm -f MoonLua-Engine-windows-x86_64.zip MoonLua-Engine-linux-x86_64.tar.gz
zip -qrX MoonLua-Engine-windows-x86_64.zip MoonLua-Engine-windows-x86_64; or exit 1
tar --owner=0 --group=0 --sort=name -czf MoonLua-Engine-linux-x86_64.tar.gz MoonLua-Engine-linux-x86_64; or exit 1
echo
sha256sum MoonLua-Engine-windows-x86_64.zip MoonLua-Engine-linux-x86_64.tar.gz
