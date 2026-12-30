# Pubblicare una release di GitTree

Questa guida descrive il percorso supportato per produrre installer locali o pubblicare una release ufficiale con aggiornamenti OTA.

## Prerequisiti

- Rust tramite `rustup`: la versione esatta è in `rust-toolchain.toml`.
- Node.js 22 o successivo e npm, usati soltanto per creare i pacchetti.
- Git disponibile nel `PATH`.
- Working tree pulito.
- Versione SemVer coerente in `package.json`.
- Per le release ufficiali: repository GitHub `giannoccarol/gittree`.
- Client ID pubblici di GitHub App e GitLab OAuth Application.
- Per macOS senza avvisi: certificato Developer ID e credenziali Apple per la notarizzazione.
- Per eliminare gli avvisi Windows: certificato Authenticode oppure adesione a un servizio gratuito per progetti open source come SignPath Foundation.

## Controlli prima della release

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Per provare l’accesso OAuth in una build locale impostare `GITTREE_GITHUB_CLIENT_ID` e `GITTREE_GITLAB_CLIENT_ID` prima di `cargo build`: i valori entrano nel programma durante la compilazione. Non aggiungere client secret: Device Flow non li richiede e GitTree non li legge.

## Build locali

Il programma da solo:

```bash
cargo build --release -p gittree-app
```

I pacchetti si creano in due passi. `packaging/stage.mjs` prepara una cartella con programma, librerie e licenze; electron-builder, usato soltanto come impacchettatore, la trasforma negli installer. Esempio per Linux:

```bash
npm ci --ignore-scripts
npm run prepare:assets
node packaging/stage.mjs x86_64-unknown-linux-gnu dist/native/linux-x64
npx electron-builder --config packaging/electron-builder.yml --prepackaged dist/native/linux-x64 --linux --x64 --publish never
```

I file finiscono in `dist/packages/`. `prepare:assets` controlla che `icon.png` sia quadrata, abbia almeno 512×512 pixel e un canale alpha.

Un programma compilato su una distribuzione recente non parte su quelle più vecchie: i pacchetti ufficiali nascono su Ubuntu 22.04 e `packaging/check-linux-packages.sh` rifiuta quelli che chiedono una glibc successiva alla 2.35.

### Compatibilità con GitTree 1.x

I client 1.x installano la 2.x come un normale aggiornamento. Perché continui a funzionare non devono cambiare:

- `appId`, `productName`, i nomi degli artefatti e `packageName: gittree-bin`;
- i manifest `latest.yml` e `latest-linux.yml`;
- `build/installer.nsh`, che gestisce l’argomento `--updated`;
- le dipendenze del pacchetto DEB: la 1.x usa `dpkg -i`, che non ne scarica di nuove. Quello che manca va portato in `lib/`.

## Release automatica con semantic-release

La release ufficiale viene generata automaticamente a ogni push su `master` tramite
[semantic-release](https://semantic-release.gitbook.io/).

### Schema di versione

GitTree segue SemVer standard a partire dalla **`1.0.0`**, la dichiarazione di
stabilità che chiude la fase di anteprima `0.x.y`.

- i **breaking change** (`feat!:`/`fix!:` o footer `BREAKING CHANGE:`) producono una **major** (`1.4.2` → `2.0.0`);
  il primo breaking change dopo `0.30.x` porta quindi la linea a `1.0.0`;
- le **nuove funzionalità** (`feat:`) producono una **minor** (`1.0.3` → `1.1.0`);
- `fix:`, `perf:`, `refactor:` e `style:` producono una **patch** (`1.0.0` → `1.0.1`);
- `docs:`, `chore:`, `test:`, `ci:`, `build:` non aprono una release.

Non creare tag a mano e non usare `npm version` per i rilasci ufficiali: lo fa il workflow.

Il workflow `.github/workflows/versioning.yml` esegue semantic-release che:
1. analizza i commit dall’ultimo tag SemVer raggiungibile su `master`;
2. determina la versione successiva dalle regole Conventional Commits;
3. aggiorna `package.json` e `package-lock.json`, da cui la compilazione legge la versione;
4. crea un commit `chore(release): X.Y.Z` attribuito al maintainer Lorenzo Giannoccaro;
5. pusha il tag `vX.Y.Z`.

La GitHub Release resta pubblicata da `github-actions[bot]`: questa identità indica
che gli artefatti provengono dalla pipeline verificata, mentre autore e committer
del commit di versione restano attribuiti al maintainer.

Il push del tag attiva `.github/workflows/release.yml` che:

1. verifica che il tag `vX.Y.Z` coincida con `package.json`;
2. verifica la presenza dei client ID OAuth pubblici;
3. esegue il gate di rilascio scoped (contract test, audit design, lint) —
   la suite completa è già eseguita dal CI sullo stesso commit;
4. crea una sola GitHub Release in stato draft;
5. costruisce Windows, macOS e Linux sui rispettivi runner;
6. valida separatamente installer, payload e manifest OTA;
7. carica nella release i file di ogni piattaforma appena sono pronti, prima i pacchetti e poi il manifest;
8. rende pubblica la release con la prima piattaforma riuscita; le altre aggiungono i loro file.

Ogni piattaforma esce quando è pronta e non aspetta le altre. Finché manca il suo file, GitTree dalla versione successiva alla 2.0.2 non annuncia l’aggiornamento; la 2.0.0, la 2.0.1 e la 2.0.2 lo annunciano e aprono la pagina della release. Una 1.x senza il suo manifest non trova l’aggiornamento: il controllo automatico non dice nulla, quello manuale mostra un errore.

Se una piattaforma fallisce, la release resta incompleta. Per una causa esterna, come una macchina macOS che GitHub non assegna, si rilanciano solo i job falliti:

```bash
gh run rerun <run> --failed
```

GitHub lo permette per 30 giorni. Se invece l’errore è nel codice serve una nuova patch. Finché nessuna piattaforma è riuscita la release resta draft: un nuovo avvio del workflow la riutilizza, elimina gli asset incompleti e ricostruisce tutto. Una release già pubblicata blocca un nuovo avvio completo, così i suoi file non vengono sovrascritti.

Non creare manualmente un tag che non corrisponde alla versione del pacchetto: `release:check` bloccherebbe la pipeline.

Configurare come GitHub Actions repository variables:

- `GITTREE_GITHUB_CLIENT_ID`;
- `GITTREE_GITLAB_CLIENT_ID`.

La release fallisce se mancano o contengono valori non validi.

## Artefatti

| Sistema | Artefatti | OTA |
| --- | --- | --- |
| Windows x64 | Installer NSIS assistito | Sì |
| macOS x64/arm64 | DMG | L’app scarica e apre il DMG |
| Linux x64 | AppImage, DEB e pacchetto Pacman | Sì |

I nomi seguono lo schema `GitTree-versione-sistema-architettura.estensione`. Il pacchetto `.pacman` è installabile su Arch Linux e derivate con `sudo pacman -U`.

La selezione degli asset è intenzionalmente restrittiva: file di debug e configurazioni interne di electron-builder non vengono caricati. Per verificare una build Windows locale senza pubblicarla:

```powershell
npm run release:assets -- --platform win --directory dist/packages --tag v0.1.0 --dry-run
```

## Firma e notarizzazione

Configurare i seguenti GitHub Actions secrets:

- `WINDOWS_CSC_LINK`
- `WINDOWS_CSC_KEY_PASSWORD`
- `MACOS_CSC_LINK`
- `MACOS_CSC_KEY_PASSWORD`
- `APPLE_API_KEY`
- `APPLE_API_KEY_ID`
- `APPLE_API_ISSUER`

Windows e Linux possono utilizzare gli aggiornamenti GitHub senza un servizio a pagamento. Una build Windows non firmata può mostrare SmartScreen; GitTree può candidarsi alla firma gratuita di [SignPath Foundation](https://signpath.org/) dopo la prima release pubblica documentata.

### Firma Windows con SignPath Foundation (gratuita per open source)

1. Registrare il progetto su [SignPath](https://signpath.org/) e configurare una signing policy.
2. Configurare i GitHub Actions secrets:
   - `SIGNPATH_API_TOKEN`;
   - `SIGNPATH_ORG_ID`;
   - `SIGNPATH_SIGNING_POLICY_ID`.
   E la repository variable obbligatoria `SIGNPATH_PROJECT_SLUG`, che identifica
   il progetto configurato su SignPath indipendentemente dal nome GitHub.
3. Dopo la pubblicazione di una release, eseguire manualmente il workflow
   `Sign Windows installer` indicando il tag: scarica l'installer NSIS dalla
   release, lo invia a SignPath, attende la firma e sostituisce l'asset nella
   release (come `-signed.exe`).
4. Verificare la firma con `Get-AuthenticodeSignature` prima di distribuire.

Con `WINDOWS_CSC_LINK` electron-builder firma l’installer, non il file `GitTree.exe` al suo interno.

Su macOS `packaging/sign-mac.sh` firma e fa autenticare l’app quando i secret sono presenti. Senza certificato applica una firma locale: l’app funziona, ma al primo avvio va autorizzata dalle impostazioni di sistema. Il percorso con certificato non è mai stato eseguito, perché i secret non sono configurati.

La quota Apple Developer resta l’unico costo non eliminabile per distribuire su macOS senza avvisi.

## Release candidate e prerelease

Versioni come `1.2.0-beta.1` vengono pubblicate automaticamente come prerelease. Una build stabile non accetta automaticamente downgrade o prerelease; una build beta continua invece a controllare il proprio canale prerelease.

## Ricetta per Arch Linux

`packaging/arch/PKGBUILD` ricostruisce il pacchetto `gittree-bin` dal `.deb` pubblicato. La release non lo aggiorna: versione, hash e `.SRCINFO` si cambiano a mano dopo la pubblicazione, come descritto in `packaging/arch/README.md`. Le dipendenze sono quelle della sezione `pacman` di `packaging/electron-builder.yml`.

## Verifica post-release

1. Installare la release su una macchina pulita.
2. Controllare icona, collegamenti e disinstallazione.
3. Avviare l’app e aprire una repository reale.
4. Pubblicare una versione patch successiva.
5. Verificare comparsa, download e installazione dell’aggiornamento.
6. Conservare la release precedente finché il rollout non è stato validato.
