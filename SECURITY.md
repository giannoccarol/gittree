# Sicurezza

## Segnalare una vulnerabilità

Non pubblicare vulnerabilità sfruttabili in una issue pubblica. Utilizzare una GitHub Security Advisory privata nel repository e includere:

- versione e sistema operativo;
- passaggi minimi per riprodurre il problema;
- impatto previsto;
- eventuale proof of concept non distruttiva.

## Modello di sicurezza

GitTree è un programma nativo: non contiene un browser né esegue JavaScript. Il contenuto dei repository è sempre trattato come dato non fidato. Git viene avviato con argomenti separati, mai attraverso una shell.

Percorsi, branch, remote e URL esterni vengono validati in `gittree-core` prima di arrivare a Git. Gli aggiornamenti OTA devono essere distribuiti tramite artefatti firmati e manifest generati dalla pipeline ufficiale.

## Versioni supportate

Durante la fase iniziale viene supportata esclusivamente l’ultima release stabile. Le correzioni di sicurezza vengono pubblicate come nuova versione patch.

