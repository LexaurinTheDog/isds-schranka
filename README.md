# Datové schránky (isds-schranka)

Samostatná desktopová aplikace pro datové schránky (ISDS) pro macOS, Windows a Linux.
Nemá žádný server pro AI agenty a s agenty není nijak propojená.

## Ke stažení
Verze 0.2.3:
- Windows: [isds-schranka-x86_64-pc-windows-msvc.zip](https://github.com/LexaurinTheDog/isds-schranka/releases/download/v0.2.3/isds-schranka-x86_64-pc-windows-msvc.zip)
- Linux: [isds-schranka-x86_64-unknown-linux-gnu.tar.gz](https://github.com/LexaurinTheDog/isds-schranka/releases/download/v0.2.3/isds-schranka-x86_64-unknown-linux-gnu.tar.gz)

Verze pro macOS, kontrolní součty a přehled změn najdete v [poznámkách k vydání](https://github.com/LexaurinTheDog/isds-schranka/releases/latest).

## Představení
Celé představení (3 minuty, MP4): [predstaveni.mp4](docs/video/predstaveni.mp4). Videa ukazují skutečnou aplikaci s ukázkovými daty; žádné skutečné schránky ani zprávy.

### Přihlášení a doručené zprávy
[![Přihlášení a doručené zprávy](docs/video/01-prihlaseni-a-dorucene.gif)](docs/video/01-prihlaseni-a-dorucene.mp4)

Uložené schránky, přihlášení, upozornění před doručením, doručené a odeslané zprávy, detail zprávy.

### Náhled příloh
[![Náhled příloh](docs/video/02-nahled-priloh.gif)](docs/video/02-nahled-priloh.mp4)

PDF, dokument Word a obrázek přímo v aplikaci.

### Doručenka
[![Doručenka](docs/video/03-dorucenka.gif)](docs/video/03-dorucenka.mp4)

Čitelný opis doručenky v PDF s průběhem doručení; uložení ZFO i PDF.

### Nová zpráva a hledání adresátů
[![Nová zpráva a hledání adresátů](docs/video/04-nova-zprava.gif)](docs/video/04-nova-zprava.mp4)

Návrhy z kontaktů, hledání v ISDS podle typu schránky, výběr adresáta, přílohy a potvrzení před odesláním.

### Přeposlání zprávy
[![Přeposlání zprávy](docs/video/05-preposlani.gif)](docs/video/05-preposlani.mp4)

Věc s předponou Fwd:, dokumenty zprávy a původní ZFO jako přílohy.

### Otevření souboru ZFO
[![Otevření souboru ZFO](docs/video/06-otevreni-zfo.gif)](docs/video/06-otevreni-zfo.mp4)

Zpráva ze souboru bez přihlášení, náhled příloh, doručenka z obálky i z načtené doručenky ZFO.

Videa vyrobíte znovu skriptem `scripts/demo-videa.sh` (potřebuje Rust a ffmpeg).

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

## Spuštění
Ze zdrojových kódů (potřebujete Rust):
```
cd isds-schranka
cargo run --release
```
Sestavenou aplikaci spustíte přímo:
- macOS: rozbalte `isds-schranka-<target>.app.zip` a spusťte `isds-schranka.app` dvojklikem,
- Windows: `isds-schranka.exe`,
- Linux: `./isds-schranka`.

## Profily, přílohy a odeslané zprávy

Název profilu může mít 1 až 32 znaků: A–Z, a–z, číslice, spojovník a podtržítko. Pokud aplikace oznámí neúplný profil, zvolte „Přidat schránku…“ a použijte nový název.

Při přidávání více dokumentů zkontrolujte před odesláním seznam příloh. Aplikace vypíše všechny soubory, které nešlo načíst. Při hromadném ukládání pokračuje po chybě dalším souborem a uvede počet uložených příloh i jednotlivé chyby.

Po potvrzeném odeslání se automaticky obnoví jen seznam odeslaných zpráv. Pokud vidíte ID odeslané zprávy, ale seznam se neobnovil, použijte „Obnovit“. Zprávu znovu neodesílejte.

## Výběr adresáta a přeposlání

Na kartě „Nová zpráva“ vyberte adresáta z nabídky kontaktů nebo z výsledků „Hledat v ISDS“. Samotné psaní adresáta nevybere. Pokud znáte ID schránky, můžete zvolit „Použít ID bez vyhledání“. Sedm číslic se vyhledává jako IČO. Po změně dotazu nebo filtru vyberte adresáta znovu.

Při přeposlání do rozepsané zprávy zvolte „Zachovat koncept“ pro návrat k detailu bez změny konceptu, nebo „Nahradit koncept“ pro přípravu přeposlání. Přílohy z obou zpráv se nespojí. Koncept se při odhlášení neukládá.

## Otevření souboru ZFO
Soubor ZFO (datovou zprávu nebo doručenku) otevřete i bez přihlášení:
1. Na úvodní stránce klikněte na „Otevřít soubor ZFO…“. Po přihlášení je v otevřené schránce vedle karet Doručené, Odeslané a Nová zpráva tlačítko „Otevřít ZFO…“. Dělá totéž, jen se z otevřeného souboru tlačítkem Zpět vrátíte do schránky. Po přihlášení navíc můžete zprávu otevřenou ze souboru přeposlat.
2. Vyberte soubor `.zfo`.
3. Datová zpráva se zobrazí jako detail s přílohami, které lze prohlížet a ukládat. Doručenka se zobrazí jako PDF v náhledu a lze ji uložit.
4. U datové zprávy je v řádku „Doručenka“ tlačítko Náhled a „Uložit PDF…“. Bez dalšího souboru ukáže čas dodání a doručení z obálky zprávy. Úplnou doručenku včetně průběhu doručení přidáte tlačítkem „Načíst doručenku ZFO…“. Aplikace zkontroluje, že doručenka patří ke stejné zprávě.

Přílohu typu ZFO uvnitř zprávy otevřete kliknutím na její název. Tlačítko „Zpět“ se vrací po jednotlivých úrovních a obnoví i dříve načtenou doručenku nadřazené zprávy. Ve Windows a Linuxu lze soubor předat i při spuštění:
```
isds-schranka cesta/k/zprave.zfo
```
Na macOS otevření dvojklikem na soubor zatím nefunguje. Aplikace neověřuje podpis ZFO, jen zobrazí obsah.

Od verze 0.2.2 se směr zprávy ze souboru určuje podle ID aktivní schránky. Bez jednoznačné shody uvádí PDF údaje odesílatele a adresáta bez označení „Naše“ a „Vaše“. Název souboru směr neurčuje.

## Autor
JUDr. Vojtěch Říha, Ph.D., RIHA legal advokátní kancelář s.r.o. Licence MIT.
