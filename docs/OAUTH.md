# Configurare OAuth per il review panel

GitTree usa Device Flow e non incorpora client secret. I client ID sono identificatori pubblici inseriti nella build dalla pipeline release.

## GitHub App

Creare una GitHub App con Device Flow attivo e callback web non utilizzata dall’app desktop. Configurare i permessi minimi:

| Area | Permesso |
| --- | --- |
| Metadata | Read-only |
| Contents | Read-only |
| Pull requests | Read and write |
| Checks | Read-only |
| Commit statuses | Read-only |

Abilitare l’accesso agli account utente necessario per leggere il profilo. Installare la GitHub App sulle organizzazioni o repository da usare con GitTree. Copiare il Client ID pubblico nella repository variable `GITTREE_GITHUB_CLIENT_ID`.

Il flusso di autorizzazione dipende dai permessi della GitHub App: GitTree non richiede lo scope OAuth generico `repo` e non gestisce un client secret.

## GitLab.com OAuth Application

Creare un’OAuth Application su GitLab.com con Device Authorization Grant abilitato e scope `api`. Copiare l’Application ID pubblico nella repository variable `GITTREE_GITLAB_CLIENT_ID`.

GitLab self-hosted non entra nel vault OAuth di questa versione: creazione, merge e azioni non supportate proseguono nel browser.

## Build

La pipeline passa le variabili alla compilazione, che scrive i valori nel programma. Senza client ID, GitHub e GitLab si collegano con un token di accesso. Il controllo:

```powershell
npm run release:check
```

fallisce quando uno dei client ID è assente o malformato.

## Archiviazione e revoca

- Account e bozze sono in `hosting-vault.bin`, cifrato con XChaCha20-Poly1305.
- La chiave è nel portachiavi del sistema: Credential Manager, Keychain o Secret Service.
- Senza portachiavi, token e bozze restano esclusivamente in memoria.
- I file cifrati dalla 1.x non sono leggibili: serve accedere di nuovo.
- Logout elimina l’account attivo del provider dal vault locale.
- La revoca server-side resta disponibile nelle impostazioni GitHub o GitLab dell’utente.

Token, refresh token e header HTTP non arrivano alle viste e non vengono inseriti nei log.
