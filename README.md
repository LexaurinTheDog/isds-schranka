# Datové schránky (isds-schranka)

Samostatná desktopová aplikace pro datové schránky (ISDS) pro macOS, Windows a Linux.
Nemá žádný server pro AI agenty a s agenty není nijak propojená.

## Funkce
- Přihlášení jménem a heslem nebo Mobilním klíčem; přihlášení se ověří před uložením profilu.
- Doručené zprávy: před prvním načtením upozornění, že se tím dodané zprávy doručují
  (§ 17 odst. 3 zákona č. 300/2008 Sb.). Detail, uložení příloh a podepsané zprávy ZFO.
- Odeslané zprávy: ZFO a doručenka.
- Nová zpráva: vyhledání adresáta, přílohy a potvrzovací obrazovka. Bez výslovného potvrzení nic neodešle.

## Kde jsou údaje
- Heslo nebo komunikační kód: úložiště systému (macOS Klíčenka, Windows Správce pověření,
  Linux Secret Service) pod službou `isds-schranka:…`.
- Profily bez tajných údajů: `~/.isds-schranka/profiles.json` (jinou složku lze nastavit proměnnou `ISDS_SCHRANKA_DIR`).
- Aplikace komunikuje jen s ISDS (`*.mojedatovaschranka.cz`, testovací `*.czebox.cz`).

Na Windows a Linuxu může uložené údaje přečíst jiný program spuštěný pod stejným uživatelem.
Na macOS to po podpisu aplikace Developer ID omezí přístupová práva položek v Klíčence.

## Sestavení
```
cargo build --release
./packaging/package.sh <target> target/release/isds-schranka pkg
```
Na Linuxu jsou potřeba balíčky `libdbus-1-dev libfontconfig1-dev libxkbcommon-dev pkg-config`.

## Autor
JUDr. Vojtěch Říha, Ph.D., RIHA legal advokátní kancelář s.r.o. Licence MIT.
