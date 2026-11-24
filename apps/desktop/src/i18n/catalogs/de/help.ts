// Settings > Help: "if X happens, then Y" answers for the situations that follow from how
// Yappers works (no central server, a mailbox for direct messages, Spaces shared between
// members' devices, several devices per account, friend and file backups). Each topic is
// one group of the page; each entry is one question (`q`) and its short answer (`a`).
// Every answer is checked against the app's behaviour; see `help.test.ts` for the shape rules.

export const helpMessages = {
  title: "Hilfe",
  description: "Was in häufigen Situationen passiert und was du tun kannst.",
  topics: {
    messages: {
      title: "Nachrichten, während du offline bist",
      entries: {
        friendOffline: {
          q: "Wenn dein Freund offline ist",
          a: "Deine Nachricht wartet bis zu 30 Tage in seinem Briefkasten und kommt an, wenn er Yappers öffnet. Deine Kopie bleibt auf deinem Gerät, und Yappers versucht es weiter, solange es geöffnet ist.",
        },
        youAway: {
          q: "Wenn du eine Weile weg warst",
          a: "Direktnachrichten an dich warten bis zu 30 Tage in deinem Briefkasten. Space-Nachrichten kommen von Mitgliedern, die online sind, wenn du zurückkehrst.",
        },
        spaceQuiet: {
          q: "Wenn niemand sonst in einem Space online ist",
          a: "Space-Nachrichten wandern zwischen den Geräten der Mitglieder, ohne Server dazwischen. Neue erreichen dich, wenn ein Mitglied, das sie hat, online kommt. Ein als Spiegel des Space eingerichtetes Gerät hält sie verfügbar.",
        },
        mailboxFull: {
          q: "Wenn ein Briefkasten meldet, dass er voll ist",
          a: "Du siehst „Der Briefkasten ist voll.“ nur, wenn diesem Server wirklich der Platz ausgeht, nicht weil sich viele Personen angemeldet haben. Warte, bis sein Betreiber Platz freigibt, oder wechsle den Briefkasten in den Einstellungen.",
        },
        selfHostedPush: {
          q: "Wenn du deinen eigenen Briefkasten-Server verwendest",
          a: "Weck-Push funktioniert auch damit. Dein Server stellt sich dem Push-Dienst mit einer von ihm signierten Nachricht vor, sodass ihn niemand in eine Liste eintragen muss. Ein Push enthält nie Nachrichteninhalte.",
        },
        wake: {
          q: "Wenn eine Weck-Benachrichtigung eintrifft",
          a: "Sie sagt nur, dass eine Nachricht oder ein Anruf wartet. Sie enthält keinen Absender, Text, Zähler für Ungelesenes oder Link; Yappers holt die Kopie aus deinem Briefkasten und öffnet sie auf deinem Gerät.",
        },
        delivery: {
          q: "Wenn eine Nachricht Gesendet, aber nicht Zugestellt sagt",
          a: "Gesendet bedeutet, dass dein Briefkasten die Kopie angenommen hat oder eine direkte Verbindung sie akzeptiert hat. Zugestellt bedeutet, dass eines der Geräte der Person bestätigt hat, dass sie ankam. Gelesen kommt von einem Briefkastenbeleg; ein direkter Freundesbeleg hat kein Gelesen.",
        },
        editDelete: {
          q: "Wenn du eine Nachricht bearbeitest oder löschst",
          a: "Eine Bearbeitung ersetzt den Text für alle, und die neueste Bearbeitung gewinnt. Löschen entfernt die Nachricht auch auf der anderen Seite, wenn die Änderung dort ankommt; ein Gerät, das sie bereits hat, kann sie bis dahin behalten.",
        },
      },
    },
    devices: {
      title: "Geräte",
      entries: {
        addDevice: {
          q: "Wenn du ein neues Gerät hinzufügst",
          a: "Zeige einen Code auf einem angemeldeten Gerät: Ein Telefon scannt den QR-Code, ein Computer tippt den Kurzcode ein. Der Code funktioniert einmal und läuft nach 5 Minuten ab. Das neue Gerät holt dann selbstständig auf.",
        },
        wordsDiffer: {
          q: "Wenn die vier Wörter nicht übereinstimmen",
          a: "Wähle „Wörter stimmen nicht überein“. Jemand anderes hat deinen Code möglicherweise gesehen. Beginne mit einem neuen Code von vorn und halte ihn aus Bildschirmfreigaben und Fotos heraus.",
        },
        removeDevice: {
          q: "Wenn du ein Gerät entfernst",
          a: "Es wird abgemeldet und bekommt keine neuen Nachrichten mehr, aber es kann nicht löschen, was es bereits hat. Zum Entfernen brauchst du die Kontoverwaltung, die du mit deinen Wiederherstellungswörtern aktivierst.",
        },
        readSync: {
          q: "Wenn du einen Chat auf einem Gerät liest",
          a: "Deine anderen Geräte zeigen ihn ebenfalls als gelesen an, und seine Benachrichtigungen verschwinden dort, auch auf einem Gerät, das damals offline war. Das gilt für deine 128 neuesten Kanäle; ältere holen auf, wenn deine Geräte zusammentreffen.",
        },
        longOffline: {
          q: "Wenn ein Gerät lange offline war",
          a: "Es holt von deinen anderen Geräten, deinem Briefkasten und Space-Mitgliedern auf, sobald es zurück ist. Nach 30 Tagen ohne Sichtkontakt gilt es als inaktiv, kann aber weiterhin neue Nachrichten lesen, bis du es entfernst.",
        },
        deviceLimit: {
          q: "Wenn du ein 33. Gerät hinzufügst",
          a: "Ein Konto kann 32 aktive Geräte gleichzeitig haben. Entferne eines, das du nicht mehr nutzt, bevor du ein weiteres koppelst; das alte Gerät kann nicht löschen, was es bereits hat.",
        },
        removeCleanup: {
          q: "Wenn du ein Gerät entfernst, kannst du löschen, was es gesendet hat",
          a: "Das Entfernen stoppt neue Inhalte, kann aber nicht löschen, was es bereits enthält. Der Dialog kann Nachrichten löschen, die es in der letzten Stunde, am letzten Tag oder in der letzten Woche gesendet hat, für alle, in gedrosselten Stapeln.",
        },
        historyMissing: {
          q: "Wenn ein neues Gerät keine alten Nachrichten zeigt",
          a: "Der Nachrichtenverlauf liegt auf Geräten, nicht auf einem Server, daher startet ein neues Gerät leer, wenn kein anderes Gerät online ist. In einem Chat bittet Verlauf anfordern die Person, ihre Kopie zu teilen; sie stimmt einmal zu, und der Zugriff gilt 7 Tage.",
        },
      },
    },
    backup: {
      title: "Backup und Wiederherstellung",
      entries: {
        recoveryWords: {
          q: "Deine Wiederherstellungswörter",
          a: "Wer deine 12 oder 24 Wörter hat, kontrolliert dein Konto, daher halte sie geheim und offline. Die Eingabe auf einer türkischen Tastatur funktioniert problemlos.",
        },
        buddies: {
          q: "Was ein Backup-Freund tut",
          a: "Ein vertrauenswürdiger Freund bewahrt eine verschlüsselte Kopie deiner Freunde, Spaces und Einstellungen auf, und du bewahrst seine auf. Keiner von euch kann die Kopie des anderen lesen, und Nachrichten sind nicht darin. Wenn 14 Tage lang niemand deine Kopie prüft, sagt Yappers es dir.",
        },
        restoreWords: {
          q: "Wenn du mit deinen Wiederherstellungswörtern wiederherstellst",
          a: "Die Wörter bringen dein Konto zurück. Freunde, Spaces und Einstellungen kommen von einem anderen Gerät, dem Backup eines vertrauenswürdigen Freundes oder einer Backup-Datei.",
        },
        startEmpty: {
          q: "Wenn du Leer starten wählst",
          a: "Du gibst das Konto sofort ein. Deine Freunde behalten dein altes Backup vorerst, und die Backups dieses Geräts warten, bis du entscheidest, was damit geschieht.",
        },
        replaceEarlier: {
          q: "Wenn Yappers bittet, dein früheres Backup zu ersetzen",
          a: "Deine Freunde bewahren noch das Backup von vor der Wiederherstellung auf. Beim Ersetzen wird es gelöscht, und was nur darin war, ist endgültig weg, daher fragt Yappers zuerst.",
        },
        noBackup: {
          q: "Wenn du ohne Backup wiederherstellst",
          a: "Freunde, die du hattest, bevor Yappers zuletzt auf deinem alten Gerät startete, finden dich wieder, wenn sie Yappers innerhalb von 7 Tagen öffnen: in etwa einer Minute oder bis zu 6 Minuten, wenn ihre App bereits offen war. Ein danach hinzugefügter Freund braucht möglicherweise eine neue Anfrage.",
        },
        noBackupSpaces: {
          q: "Wenn du ohne Backup wiederherstellst, was ist mit deinen Spaces",
          a: "Sie kommen von selbst zurück: aus einem in deinem Briefkasten aufbewahrten Eintrag, von Freunden, wenn du dich wieder verbindest, oder aus einer verschlüsselten Kopie in einem öffentlichen Verzeichnis. Jeder erscheint als möglich, bis der Space bestätigt, dass du noch Mitglied bist.",
        },
        restoreServersDown: {
          q: "Wenn die Server von Yappers während einer Wiederherstellung ausfallen",
          a: "Freunde können deine Spaces trotzdem zurückbringen, wenn du dich wieder verbindest. Die Kopie im öffentlichen Verzeichnis hält etwa 2 Stunden und wird von einem deiner Geräte aktualisiert, das online ist. Im privaten Modus wird sie nur über die eigenen Relays von Yappers gesendet.",
        },
        fileBackup: {
          q: "Wenn du eine Backup-Datei verwendest",
          a: "Backup exportieren speichert eine verschlüsselte Kopie deiner Freunde, Spaces, Blockierungen und deines Profils. Beim Importieren wird Fehlendes hinzugefügt und Einstellungen aus der Datei übernommen, es sei denn, sie ist älter als dein neuestes Backup.",
        },
        restoreMessages: {
          q: "Wenn du mit deinen Wörtern wiederherstellst, kommen Nachrichten zurück",
          a: "Die Wörter stellen dein Konto wieder her, nicht deine Chats. Nachrichten kommen nur zurück, wenn ein anderes Gerät, ein Freund, der den Verlauf teilt, oder ein Space-Mitglied sie noch hat; eine Backup-Datei enthält keine.",
        },
        backupSize: {
          q: "Wenn du dich fragst, wie groß ein Backup ist",
          a: "Eine Backup-Datei ist höchstens 16 MiB groß. Sie enthält Freunde, Spaces, Blockierungen, Profil und Einstellungen, nie Nachrichten oder Anhänge, und sie wird aufgefüllt, damit ihre Größe nicht verrät, wie viele du hast.",
        },
        buddyMutual: {
          q: "Wenn ein Freund dein Backup aufbewahren möchte",
          a: "Ihr müsst euch gegenseitig vertrauen: Einseitiges Vertrauen tauscht nur Erklärungen aus, und es wird keine Datei übertragen. Bei der Prüfung weist dein Backup-Freund nach, dass er die exakte Kopie hat.",
        },
        revealWords: {
          q: "Wenn du deine Wiederherstellungswörter anzeigst",
          a: "Yappers fragt nach deinem App-Passwort oder nach der Bestätigung deines Geräts, wenn du keines festgelegt hast. Eine Webseite oder Bildschirmfreigabe kann das nicht bestätigen.",
        },
      },
    },
    people: {
      title: "Freunde und Blockieren",
      entries: {
        block: {
          q: "Wenn du jemanden blockierst",
          a: "Eure Freundschaft endet, und Anfragen und Nachrichten der Person werden abgelehnt. Die Person wird nicht informiert, und dein Chatverlauf bleibt.",
        },
        unblock: {
          q: "Wenn du die Blockierung aufhebst",
          a: "Ihr seid nicht wieder Freunde. Sende eine neue Anfrage, wenn du das möchtest.",
        },
        friendLimit: {
          q: "Wie viele Freunde du haben kannst",
          a: "Es gibt kein kleines Limit: Yappers schafft bis zu 16.384 Freunde. Eine sehr lange Liste wiederherzustellen dauert einfach etwas länger.",
        },
        requestBudget: {
          q: "Wenn du viele Freundschaftsanfragen sendest",
          a: "Ein Konto kann etwa 200 pro Stunde senden. Ein neues Konto startet mit weniger und darf mit der Zeit mehr. Beim Empfangen von Anfragen hat niemand ein Limit.",
        },
        requestExpiry: {
          q: "Wenn eine Freundschaftsanfrage unbeantwortet bleibt",
          a: "Eine Anfrage von jemandem, mit dem du nicht verbunden bist, läuft nach 30 Tagen ab, wenn niemand antwortet. Du kannst jederzeit eine neue senden.",
        },
        requestPreparing: {
          q: "Wenn eine Anfrage Anfrage wird vorbereitet sagt",
          a: "Dein Gerät leistet etwas Arbeit, um zu zeigen, dass die Anfrage kein Spam ist. Das kann länger dauern, wenn sich viele Personen anmelden. Halte den Dialog offen, bis es fertig ist.",
        },
        groupSize: {
          q: "Wie viele Personen eine Gruppe fasst",
          a: "Eine Gruppe fasst bis zu 1.000 Personen. Für eine größere Community verwende einen Space.",
        },
        ignored: {
          q: "Wenn du eine Freundschaftsanfrage ignorierst",
          a: "Ignorieren verbirgt die Anfrage und legt neue Anfragen dieser Person 7 Tage lang still ab. Du kannst sie weiterhin aus der Liste Ignoriert annehmen oder entfernen, damit die Person erneut fragen kann.",
        },
        perSender: {
          q: "Wenn eine Person dir ständig Anfragen sendet",
          a: "Dein Briefkasten nimmt bis zu 6 Anfragen pro Stunde von derselben Person an, oder 32 über deinen Einladungslink; mehr werden bis zur nächsten Stunde abgelehnt. Jeder Absender wird einzeln gezählt, sodass ein Spammer nie andere daran hindert, dich zu erreichen.",
        },
        strikes: {
          q: "Wenn du Anfragen zu schnell sendest",
          a: "Das Überschreiten der Rate oder das Fälschen der Spamprüfung bringt einen Verstoß. Jeder Verstoß halbiert dein stündliches Anfragelimit für den Rest des UTC-Tages, bis auf eine; eine ehrliche Anfrage unterhalb des Arbeitsaufwands wird nur verworfen.",
        },
        friendCode: {
          q: "Wenn ein Freundescode nicht mehr funktioniert",
          a: "Ein kurzer Freundescode gilt 24 Stunden und ändert sich täglich. Dein dauerhafter Code oder QR-Code funktioniert, bis du ihn änderst.",
        },
        safetyWords: {
          q: "Wenn du sicher sein willst, dass ein Freund wirklich er ist",
          a: "Öffne sein Profil und wähle Sicherheitswörter prüfen. Vergleiche beide Reihen mit sechs Wörtern persönlich oder in einem Anruf. Wenn sie übereinstimmen, hat niemand seinen Kontoschlüssel ausgetauscht; wenn nicht, vertraue diesem Chat nicht und prüfe, wie du an seinen Code gekommen bist.",
        },
      },
    },
    spaces: {
      title: "Spaces",
      entries: {
        removed: {
          q: "Wenn jemand aus einem Space entfernt wird",
          a: "Die Person verliert den Zugriff auf seine Kanäle, und von ihr erstellte Einladungen oder Beitrittslinks funktionieren nicht mehr. Eine neue Einladung lässt sie wieder beitreten.",
        },
        banned: {
          q: "Wenn jemand gesperrt wird",
          a: "Die Person kann nicht wieder beitreten, bis sie entsperrt wird, und früher von ihr erstellte Einladungen funktionieren nicht mehr.",
        },
        afterRemoval: {
          q: "Direkt nach einer Entfernung",
          a: "Neue Nachrichten werden vor der Person weggeschlossen, sobald ein Admin online ist, normalerweise innerhalb von 10 Minuten. Bis dahin zeigt der Kanal einen Hinweis.",
        },
        joinHistory: {
          q: "Wenn du einem Space beitrittst",
          a: "Wähle, wie viel Verlauf geladen wird: 7, 30 oder 90 Tage oder alles. Manche Spaces zeigen neuen Mitgliedern nur, was nach ihrem Beitritt gesendet wird.",
        },
        joinEdge: {
          q: "Wenn du Nachrichten von kurz vor deinem Beitritt siehst",
          a: "Geräteuhren können etwas abweichen, daher kann ein Beitritt bis zu 5 Minuten davor einschließen.",
        },
        roles: {
          q: "Wenn eine Option in einem Space fehlt",
          a: "Deine Rolle entscheidet darüber. Das Soundboard verwenden, Sounds verwalten, Emoji und Sticker verwalten, Apps installieren und Spiegeln sind separate Berechtigungen, die ein Admin vergeben kann.",
        },
        mirror: {
          q: "Wenn du einen Space spiegelst",
          a: "Dieses Gerät behält den Verlauf und die Dateien des Space und teilt sie mit Mitgliedern, solange Yappers läuft.",
        },
        leave: {
          q: "Wenn du einen Space verlässt",
          a: "Du verlierst den Zugriff auf seine Kanäle. Nur eine neue Einladung bringt dich zurück.",
        },
        memberLimit: {
          q: "Wenn ein Space sehr groß wird",
          a: "Ein Space fasst bis zu 5.000 Mitglieder, eine Gruppe bis zu 1.000. Für eine größere Community teile sie in mehrere Spaces auf.",
        },
        joinPolicy: {
          q: "Wenn ein Space-Link dich nicht hereinlässt",
          a: "Ein Space kann nur mit Einladung zugänglich sein, ein Mitglied muss jedem Beitritt über den Link zustimmen, oder jeder mit dem Link kommt hinein. Links können auch ablaufen, ein Nutzungslimit haben oder eine Genehmigung brauchen; bitte ein Mitglied um einen neuen.",
        },
        ownership: {
          q: "Wenn der Eigentümer einen Space übergibt",
          a: "Der Space wechselt erst, wenn die gewählte Person annimmt. Wenn zwei Personen gleichzeitig annehmen, hat er keinen Eigentümer, bis alle bis auf eine zurücktreten.",
        },
        mirrorLimit: {
          q: "Wenn du das Speicherlimit eines Spiegels änderst",
          a: "Ein gespiegelter Space behält standardmäßig Dateien bis 25 GB; du kannst 1 GB oder mehr oder unbegrenzt einstellen. Ein Gerät kann bis zu 256 Spaces spiegeln, und nur solange Yappers läuft.",
        },
        spaceCap: {
          q: "Wenn du das Limit des Space-Verzeichnisses erreichst",
          a: "Das Space-Verzeichnis eines Kontos fasst bis zu 1.024 Spaces. Ist es voll, werden Erstellen und Beitreten abgelehnt; verlasse zuerst einen Space. Spaces, die du längere Zeit nicht geöffnet hast, schlafen im Hintergrund und kosten fast nichts.",
        },
      },
    },
    apps: {
      title: "Mini-Apps",
      entries: {
        sealed: {
          q: "Worauf eine Mini-App zugreifen kann",
          a: "Mini-Apps laufen in einer abgeschotteten Ansicht ohne Internetzugriff. Gib niemals deine Wiederherstellungswörter in eine ein.",
        },
        appRoom: {
          q: "Was ein App-Raum ist",
          a: "Ein Space-Kanal, der eine Mini-App für alle darin ausführt. Jemand, der Apps installieren darf, wählt sie aus.",
        },
        appChange: {
          q: "Wenn sich die App des Raums ändert",
          a: "Aktualisieren behält die Daten aller. Ersetzen startet die App neu, sodass nicht mehr angezeigt wird, was alle zuvor getan haben.",
        },
        ledger: {
          q: "Wenn ein Raum ein Ledger ist",
          a: "Jede Aktualisierung wird mit Absender und Zeitpunkt aufbewahrt. Niemand kann frühere Aktualisierungen entfernen oder die App neu starten.",
        },
        appArriving: {
          q: "Wenn die App eines Raums noch unterwegs ist",
          a: "Jedes Gerät prüft, ob die App-Datei zu der festgelegten passt, damit alle dieselbe App ausführen. Sie kommt mit dem Raum.",
        },
        live: {
          q: "Live-Sitzungen",
          a: "Live-Sitzungen funktionieren in Direktnachrichten und App-Räumen. Du kannst keiner beitreten, während du in einem Anruf bist, und eine volle Sitzung nimmt niemanden mehr auf.",
        },
        removeApp: {
          q: "Wenn du eine App aus einem Chat entfernst",
          a: "Die App und alles, was sie gespeichert hat, werden nur auf diesem Gerät gelöscht. Die Nachricht bleibt, und die anderen behalten ihre Kopie.",
        },
        lostAccess: {
          q: "Wenn jemand entfernt wird oder eine Berechtigung verliert",
          a: "Die Person kann keine neuen Aktualisierungen senden, aber frühere bleiben, wie Nachrichten. Eine Aktualisierung, die gleichzeitig mit der Änderung gesendet wurde, kann auf Geräten bleiben, die sie bereits angewendet haben. Um einen Raum zu leeren, ersetze seine App.",
        },
        polls: {
          q: "Wenn du eine Umfrage erstellst",
          a: "Eine Umfrage hat 2 bis 10 Optionen, eine Frage mit 300 Zeichen und Optionen mit 80 Zeichen. Stimmen können geändert oder zurückgezogen werden, und jede Person hat eine aktuelle Stimme.",
        },
        appSize: {
          q: "Wenn eine Mini-App zu groß ist",
          a: "Eine Mini-App-Datei kann bis zu 10 MiB groß sein. Größere werden abgelehnt, bevor sie hinzugefügt werden.",
        },
        asksForWords: {
          q: "Wenn eine Mini-App nach deinen Wiederherstellungswörtern fragt",
          a: "Das ist ein Betrugsversuch. Eine Mini-App braucht niemals deine Wiederherstellungswörter, dein Passwort oder Kartendaten. Schließe sie und melde es der Person, die sie gesendet hat.",
        },
      },
    },
    media: {
      title: "Anrufe, Töne und GIFs",
      entries: {
        soundboard: {
          q: "Soundboard-Limits",
          a: "Ein Space fasst bis zu 48 Sounds, jeder bis zu 5 Sekunden. Du kannst die Sounds einer Person leiser stellen oder stummschalten.",
        },
        windowShare: {
          q: "Wenn ein geteiltes Fenster ruckelt",
          a: "Ein verdecktes oder minimiertes Fenster aktualisiert langsam. Halte es sichtbar oder teile deinen ganzen Bildschirm.",
        },
        gifs: {
          q: "Woher GIFs kommen",
          a: "GIFs werden direkt von GIPHY geladen, daher sieht GIPHY deine IP-Adresse. Im privaten Modus fragt Yappers zuerst, und empfangene GIFs warten, bis du sie antippst.",
        },
        stickers: {
          q: "Warum Sticker von selbst laden",
          a: "Sticker kommen von deinen Freunden und Spaces, nicht von einem anderen Dienst, daher laden sie von selbst.",
        },
        callSize: {
          q: "Wenn ein Anruf sehr groß wird",
          a: "Ein Anruf fasst bis zu 75 Personen. Video und Bildschirmfreigabe nutzen denselben Anruf.",
        },
        callRing: {
          q: "Wenn ein Anruf nicht angenommen wird",
          a: "Ein Direktanruf klingelt 30 Sekunden; die Wählfunktion eines Geräts gibt nach 15 Sekunden auf. Ein Anruf kann bis zu 24 Stunden dauern, und Yappers zeichnet Anrufe nicht auf.",
        },
      },
    },
    files: {
      title: "Dateien und Fotos",
      entries: {
        receivedFile: {
          q: "Wenn du eine Datei empfängst",
          a: "Yappers prüft den Typ und gefährliche Endungen, kodiert Bilder neu und prüft Archive auf Einträge, die ausgeführt werden oder ausbrechen könnten. Es ist kein Virenscanner, daher öffne keine Dateien, denen du nicht vertraust.",
        },
        photoMetadata: {
          q: "Wenn du ein Foto sendest",
          a: "Yappers entfernt Standort und andere versteckte Details aus Fotos und standardmäßig auch aus Dokumenten, Audio und Video. Wenn ein Format nicht bereinigt werden kann, sagt Yappers es dir, und du entscheidest, ob du es sendest.",
        },
      },
    },
    privacy: {
      title: "Privatsphäre und Konten",
      entries: {
        privateMode: {
          q: "Was der private Modus ändert",
          a: "Alles läuft über Relays, sodass Personen, mit denen du sprichst, deine Netzwerkadresse nicht sehen. Relays sehen sie, aber nie deine Nachrichten. Anrufe und Bildschirmfreigaben können an Qualität verlieren, und Vorschauen und Weck-Push sind anfangs aus.",
        },
        accounts: {
          q: "Wenn du mehr als ein Konto hast",
          a: "Es ist immer nur ein Konto offen; die anderen benachrichtigen dich weiterhin, und ihre Nachrichten warten bis zu 30 Tage. Konten mit einem App-Passwort erhalten nur Push-Benachrichtigungen.",
        },
        sharing: {
          q: "Wenn ein nicht verwendetes Konto weiter teilt",
          a: "Mit Hinweise und Teilen hält es seine Spaces und Dateien für andere verfügbar. Bei Akkubetrieb oder getakteten Netzwerken pausiert es, und Personen in deinen Spaces sehen vielleicht, dass diese Konten ein Gerät teilen.",
        },
        inactiveModes: {
          q: "Wenn du ein ungenutztes Konto angemeldet lässt",
          a: "Standardmäßig läuft es im Hintergrund für Nachrichten, Anrufe und Hinweise. Hinweise und Teilen stellt auch seine Spaces und Dateien bereit; Aus lässt nur Push-Benachrichtigungen. Auf einem Telefon läuft nur das offene Konto.",
        },
        appLock: {
          q: "Wenn du Yappers sperrst",
          a: "Mit einem App-Passwort startet Yappers gesperrt und nichts verbindet sich, bis du entsperrst. Wenn du es später sperrst, laufen Sync, Anrufe und Übertragungen weiter, aber Benachrichtigungen zeigen keinen Inhalt mehr.",
        },
      },
    },
    privacyServers: {
      title: "Privatsphäre und Server",
      entries: {
        serversSee: {
          q: "Wenn du dich fragst, was die Server von Yappers sehen",
          a: "Relays sehen Verbindungen, Adressen und Zeitpunkte, aber keine Nachrichten oder Dateien. Der Briefkasten sieht Umschlagdetails wie Größe und Zeitpunkt, nicht den Inhalt. Der Push-Dienst sieht deinen Gerätetoken und ob eine Nachricht oder ein Anruf wartet.",
        },
        standardPrivate: {
          q: "Wenn du Standard und Privat vergleichst",
          a: "Standard versucht eine direkte Verbindung, die dem anderen Gerät deine Netzwerkadresse zeigt. Privat überspringt öffentliche Pfade und teilt nur lokale Adressen in deinem eigenen WLAN; alles andere läuft über Relays, denen du vertraust.",
        },
        publicFallback: {
          q: "Wenn unsere Relays nicht erreichbar sind",
          a: "Im Standardmodus wartet Yappers 45 Sekunden, prüft seine eigenen Relays und leiht sich, wenn keines antwortet, als letzten Ausweg öffentliche Relays. Es verlässt sie, sobald eines seiner eigenen Relays antwortet. Der private Modus verwendet sie nie.",
        },
        ownRelay: {
          q: "Wenn du dein eigenes Relay betreibst",
          a: "Du kannst bis zu drei eigene Relays hinzufügen und statt der Standard-Relays verwenden. Ein von einem Space vorgeschlagenes Relay wird erst verwendet, nachdem du diesem Space vertraust.",
        },
      },
    },
    limits: {
      title: "Limits",
      entries: {
        messageLength: {
          q: "Wenn eine Nachricht sehr lang ist",
          a: "Eine Nachricht kann bis zu 4.000 Zeichen enthalten, einschließlich Bildunterschriften und Bearbeitungen. Längerer Text wird vor dem Senden abgelehnt.",
        },
        fileSize: {
          q: "Wenn eine Datei sehr groß ist",
          a: "Eine Datei kann bis zu 64 GiB groß sein. Yappers teilt sie in verschlüsselte 1-MiB-Stücke und prüft jedes Stück beim Herunterladen.",
        },
        messageRate: {
          q: "Wenn du Nachrichten sehr schnell sendest",
          a: "In einem Space-Kanal kann eine Person 5 neue Nachrichten in 5 Sekunden senden. Der Slow-Modus kann strenger sein.",
        },
      },
    },
    startup: {
      title: "Start und Zeit",
      entries: {
        startFresh: {
          q: "Wenn Yappers seine Daten nicht lesen kann",
          a: "Neu anfangen legt die alten Daten beiseite und löscht sie nie. Du kannst später zurückholen, was lesbar ist, und den alten Ordner löschen, wenn du fertig bist.",
        },
        newerData: {
          q: "Wenn eine neuere Yappers-Version deine Daten geschrieben hat",
          a: "Aktualisiere die App, um sie zu öffnen. Ein Neuanfang legt diese Daten stattdessen beiseite.",
        },
        clock: {
          q: "Wenn die Uhr deines Geräts falsch geht",
          a: "Geräte, die mehr als 5 Minuten auseinanderliegen, können sich nicht koppeln, und andere Schritte können fehlschlagen. Aktiviere automatisches Datum und automatische Uhrzeit.",
        },
      },
    },
  },
};
