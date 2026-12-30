# Architettura degli aggiornamenti OTA

GitTree legge le GitHub Releases, scarica il file adatto a come è stato installato e lo fa installare dal sistema. Il codice è in `crates/gittree-services/src/updates.rs`.

## Flusso applicativo

1. Il controllo è attivo solo nelle build di rilascio.
2. La prima verifica avviene dopo 15 secondi, quindi ogni sei ore.
3. Una versione disponibile viene mostrata nella barra comandi, ma solo se la release contiene già il file per questa installazione. Se manca, viene proposta la più recente che lo ha. Chi ha compilato GitTree da sé viene avvisato comunque.
4. Il download parte soltanto dopo l’azione dell’utente.
5. L’installazione richiede un secondo comando esplicito. Fanno eccezione AppImage e Windows: un aggiornamento scaricato e non ancora installato viene installato alla chiusura di GitTree, senza riavviarlo. Pacman, DEB e macOS non installano mai nulla alla chiusura.
6. Un file già scaricato e integro viene riutilizzato al controllo successivo. Un pacchetto Pacman o DEB viene riproposto all’avvio anche senza rete.
7. Se il programma su disco viene sostituito mentre GitTree è aperto, un avviso invita a riavviarlo.

L’impronta SHA-256 pubblicata da GitHub viene verificata dopo il download e di nuovo subito prima dell’installazione.

| Installazione | Come riconosce il tipo | Installazione dell’aggiornamento |
| --- | --- | --- |
| Pacman | `resources/package-type` | `pkexec pacman -U`, poi riavvio |
| DEB | `resources/package-type` | `pkexec apt-get install`, poi riavvio |
| AppImage | variabile `APPIMAGE` | sostituzione del file, poi riavvio |
| Windows | sistema operativo | installer NSIS con `--updated` |
| macOS | sistema operativo | apertura del DMG |
| Altro | | pagina della release |

Su Windows (`oneClick: false`) l’installazione iniziale mantiene il wizard assistito. Con `--updated`, `build/installer.nsh` salta scelta della modalità e pagina finale, lascia solo la barra di avanzamento e riavvia l’app.

## Passaggio dalla 1.x

GitTree 1.x usa `electron-updater`, che legge i manifest `latest*.yml` e ne verifica lo SHA-512. La 2.x non li usa più, ma vanno pubblicati finché esistono installazioni 1.x. Dopo l’installazione da Pacman o DEB la 1.x si chiude e va riaperta a mano. L’elenco dei repository resta; account e preferenze vanno impostati di nuovo.

Le installazioni 1.x su distribuzioni con glibc precedente alla 2.35 (Ubuntu 20.04, Debian 11) non possono usare la 2.x: il pacchetto DEB si rifiuta di installarsi, mentre l’AppImage viene sostituita e non parte.

## Stati

`Disabled → Idle → Checking → Available → Downloading → Downloaded → Installing`

Gli errori dei controlli periodici non interrompono il lavoro dell’utente.

## Artefatti richiesti

La pipeline valida e pubblica:

- `latest.yml` per Windows;
- `latest-linux.yml` per Linux;
- installer, AppImage, pacchetto Pacman, DMG e relativi file `.blockmap`.

Non rinominare o rimuovere manualmente i manifest da una release.

Ogni release nasce come draft. La prima piattaforma pronta carica i suoi file e la rende pubblica, le altre aggiungono i loro. I pacchetti vengono caricati prima del manifest, così un client che lo legge trova sempre il file. Una build fallita non carica nulla: chi usa quel sistema resta alla versione precedente.

## Sicurezza

- Il provider è vincolato al repository GitHub scritto nel programma.
- Le impronte arrivano da GitHub insieme all’elenco dei file.
- I downgrade sono disabilitati.
- Le prerelease sono accettate solo da una versione che appartiene già a un canale prerelease.
- La firma del codice deve essere configurata prima della distribuzione pubblica.
- Nessun token di pubblicazione o aggiornamento viene distribuito dentro l’app: il repository di aggiornamento deve rimanere pubblico per questo modello.
- Il token GitHub Actions ha permesso di scrittura soltanto nei job che creano o aggiornano la release.
- I client ID OAuth pubblici inclusi nella build non autorizzano la pubblicazione di release e sono separati dai token utente cifrati a runtime.

## Costi operativi

Con un repository pubblico, GitHub Releases ospita installer e manifest e GitHub Actions esegue le build sui runner standard senza richiedere un server applicativo. Windows può partire unsigned e candidarsi successivamente alla firma gratuita SignPath per progetti open source. Linux non richiede un certificato commerciale. La firma e notarizzazione macOS richiedono invece l’adesione Apple appropriata.

## Rollback

Un rollback non deve riutilizzare lo stesso numero di versione. Pubblicare una nuova patch contenente il codice stabile precedente. La modifica di un artefatto già pubblicato rende ambiguo il manifest e deve essere evitata.
