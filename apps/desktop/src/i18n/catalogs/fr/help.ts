// Settings > Help: "if X happens, then Y" answers for the situations that follow from how
// Yappers works (no central server, a mailbox for direct messages, Spaces shared between
// members' devices, several devices per account, friend and file backups). Each topic is
// one group of the page; each entry is one question (`q`) and its short answer (`a`).
// Every answer is checked against the app's behaviour; see `help.test.ts` for the shape rules.

export const helpMessages = {
  title: "Aide",
  description: "Ce qui se passe dans les situations courantes, et ce que tu peux faire.",
  topics: {
    messages: {
      title: "Messages hors ligne",
      entries: {
        friendOffline: {
          q: "Si ton ami est hors ligne",
          a: "Ton message attend dans sa boîte aux lettres jusqu'à 30 jours et arrive quand il ouvre Yappers. Ta copie reste sur ton appareil, et Yappers continue d'essayer tant que l'appli est ouverte.",
        },
        youAway: {
          q: "Si tu as été absent un moment",
          a: "Les messages privés qui t'ont été envoyés attendent dans ta boîte aux lettres jusqu'à 30 jours. Les messages de Space viennent des membres en ligne à ton retour.",
        },
        spaceQuiet: {
          q: "Si personne d'autre dans un Space n'est en ligne",
          a: "Les messages de Space voyagent entre les appareils des membres, sans serveur entre eux. Les nouveaux t'arrivent quand un membre qui les détient se connecte. Un appareil défini comme miroir du Space les garde disponibles.",
        },
        mailboxFull: {
          q: "Si une boîte aux lettres dit qu'elle est pleine",
          a: "Tu ne vois « La boîte aux lettres est pleine. » que si ce serveur manque vraiment d'espace, pas parce que beaucoup de gens se sont inscrits. Attends que son opérateur libère de l'espace, ou change de boîte aux lettres dans les réglages.",
        },
        selfHostedPush: {
          q: "Si tu utilises ton propre serveur de boîte aux lettres",
          a: "Les notifications de réveil fonctionnent aussi avec. Ton serveur se présente au service de notifications avec un message qu'il signe, personne n'a donc à l'ajouter à une liste. Une notification ne transporte jamais le contenu d'un message.",
        },
        wake: {
          q: "Si une notification de réveil arrive",
          a: "Elle dit seulement qu'un message ou un appel attend. Elle ne contient ni expéditeur, ni texte, ni nombre de non-lus, ni lien ; Yappers récupère la copie dans ta boîte aux lettres et l'ouvre sur ton appareil.",
        },
        delivery: {
          q: "Si un message affiche Envoyé mais pas Livré",
          a: "Envoyé signifie que ta boîte aux lettres a pris la copie ou qu'une connexion directe l'a acceptée. Livré signifie qu'un des appareils de ton ami a confirmé son arrivée. Lu vient d'un reçu de la boîte aux lettres ; un reçu direct d'ami n'a pas de Lu.",
        },
        editDelete: {
          q: "Si tu modifies ou supprimes un message",
          a: "Une modification remplace le texte pour tout le monde et la plus récente gagne. Supprimer retire aussi le message de l'autre côté quand le changement y arrive, mais un appareil qui l'a déjà peut le garder jusque-là.",
        },
      },
    },
    devices: {
      title: "Appareils",
      entries: {
        addDevice: {
          q: "Si tu ajoutes un nouvel appareil",
          a: "Affiche un code sur un appareil connecté : un téléphone scanne le QR, un ordinateur tape le code court. Le code fonctionne une fois et expire après 5 minutes. Le nouvel appareil se met ensuite à jour tout seul.",
        },
        wordsDiffer: {
          q: "Si les quatre mots ne correspondent pas",
          a: "Choisis « Ils ne correspondent pas ». Quelqu'un d'autre a peut-être vu ton code. Recommence avec un nouveau code et garde-le hors des partages d'écran et des photos.",
        },
        removeDevice: {
          q: "Si tu retires un appareil",
          a: "Il est déconnecté et cesse de recevoir les nouveaux messages, mais il ne peut pas effacer ce qu'il a déjà. Retirer un appareil demande la gestion du compte, que tu actives avec tes mots de récupération.",
        },
        readSync: {
          q: "Si tu lis une conversation sur un appareil",
          a: "Tes autres appareils l'affichent aussi comme lue, et ses notifications disparaissent là-bas, même sur un appareil qui était hors ligne à ce moment. Cela couvre tes 128 salons les plus récents ; les plus anciens se mettent à jour quand tes appareils se retrouvent.",
        },
        longOffline: {
          q: "Si un appareil est resté longtemps hors ligne",
          a: "Il se met à jour depuis tes autres appareils, ta boîte aux lettres et les membres du Space dès son retour. Après 30 jours sans être vu, il apparaît comme inactif, mais il peut encore lire les nouveaux messages jusqu'à ce que tu le retires.",
        },
        deviceLimit: {
          q: "Si tu ajoutes un 33e appareil",
          a: "Un compte peut avoir 32 appareils actifs à la fois. Retires-en un que tu n'utilises plus avant d'en associer un autre ; l'ancien appareil ne peut pas effacer ce qu'il a déjà.",
        },
        removeCleanup: {
          q: "Si tu retires un appareil, peux-tu supprimer ce qu'il a envoyé",
          a: "Le retrait l'empêche de recevoir du nouveau mais ne peut pas effacer ce qu'il détient déjà. La boîte de dialogue peut supprimer les messages qu'il a envoyés dans la dernière heure, le dernier jour ou la dernière semaine, pour tout le monde, par lots espacés.",
        },
        historyMissing: {
          q: "Si un nouvel appareil n'affiche pas les anciens messages",
          a: "L'historique des messages vit sur les appareils, pas sur un serveur : un nouvel appareil sans autre appareil en ligne démarre donc vide. Dans une conversation, Demander l'historique invite cet ami à partager sa copie ; il approuve une fois, et l'accès dure 7 jours.",
        },
      },
    },
    backup: {
      title: "Sauvegarde et récupération",
      entries: {
        recoveryWords: {
          q: "Tes mots de récupération",
          a: "Quiconque a tes 12 ou 24 mots contrôle ton compte : garde-les privés et hors ligne. Les saisir sur un clavier turc fonctionne sans problème.",
        },
        buddies: {
          q: "Ce que fait un ami de sauvegarde",
          a: "Un ami de confiance garde une copie chiffrée de tes amis, de tes Spaces et de tes réglages, et tu gardes la sienne. Ni toi ni ton ami ne pouvez lire la copie de l'autre, et les messages n'y sont pas. Si personne ne vérifie ta copie pendant 14 jours, Yappers te prévient.",
        },
        restoreWords: {
          q: "Si tu restaures avec tes mots de récupération",
          a: "Les mots font revenir ton compte. Les amis, les Spaces et les réglages viennent d'un autre appareil, de la sauvegarde d'un ami de confiance ou d'un fichier de sauvegarde.",
        },
        startEmpty: {
          q: "Si tu choisis Démarrer à vide",
          a: "Tu entres tout de suite dans le compte. Tes amis gardent ton ancienne sauvegarde pour l'instant, et les sauvegardes de cet appareil attendent que tu décides quoi en faire.",
        },
        replaceEarlier: {
          q: "Si Yappers demande de remplacer ta sauvegarde précédente",
          a: "Tes amis détiennent encore la sauvegarde d'avant la restauration. La remplacer la supprime, et ce qui n'existait que dans celle-ci est perdu pour de bon : c'est pourquoi Yappers demande d'abord.",
        },
        noBackup: {
          q: "Si tu restaures sans aucune sauvegarde",
          a: "Les amis que tu avais avant le dernier démarrage de Yappers sur ton ancien appareil te retrouvent quand ils ouvrent Yappers dans les 7 jours : en une minute environ, ou jusqu'à 6 minutes si leur appli était déjà ouverte. Un ami ajouté après cela peut avoir besoin d'une nouvelle demande.",
        },
        noBackupSpaces: {
          q: "Si tu restaures sans sauvegarde, qu'en est-il de tes Spaces",
          a: "Ils reviennent tout seuls : depuis un enregistrement conservé dans ta boîte aux lettres, depuis tes amis quand tu te reconnectes, ou depuis une copie chiffrée dans un annuaire public. Chacun apparaît comme possible jusqu'à ce que le Space confirme que tu en es toujours membre.",
        },
        restoreServersDown: {
          q: "Si les serveurs de Yappers sont indisponibles pendant une restauration",
          a: "Tes amis peuvent quand même faire revenir tes Spaces quand tu te reconnectes. La copie de l'annuaire public dure environ 2 heures et est rafraîchie par un de tes appareils en ligne. En mode privé, elle n'est envoyée que via les propres relais de Yappers.",
        },
        fileBackup: {
          q: "Si tu utilises un fichier de sauvegarde",
          a: "Exporter une sauvegarde enregistre une copie chiffrée de tes amis, de tes Spaces, de tes blocages et de ton profil. L'importer ajoute ce qui manque et reprend les réglages du fichier, sauf s'il est plus ancien que ta sauvegarde la plus récente.",
        },
        restoreMessages: {
          q: "Si tu restaures avec tes mots, les messages reviennent-ils",
          a: "Les mots restaurent ton compte, pas tes conversations. Les messages ne reviennent que si un autre appareil, un ami qui partage l'historique ou un membre du Space les a encore ; un fichier de sauvegarde n'en contient aucun.",
        },
        backupSize: {
          q: "Si tu te demandes la taille d'une sauvegarde",
          a: "Un fichier de sauvegarde fait au maximum 16 Mio. Il contient les amis, les Spaces, les blocages, le profil et les réglages, jamais les messages ni les pièces jointes, et il contient du remplissage pour que sa taille ne révèle pas combien tu en as.",
        },
        buddyMutual: {
          q: "Si un ami veut garder ta sauvegarde",
          a: "Il faut se faire confiance mutuellement : une confiance à sens unique n'échange que des déclarations, aucun fichier ne circule. Une fois vérifié, ton ami de sauvegarde prouve qu'il détient la copie exacte.",
        },
        revealWords: {
          q: "Si tu affiches tes mots de récupération",
          a: "Yappers demande ton mot de passe d'appli, ou la confirmation de ton appareil si tu n'en as pas défini. Une page web ou un partage d'écran ne peut pas l'approuver.",
        },
      },
    },
    people: {
      title: "Amis et blocage",
      entries: {
        block: {
          q: "Si tu bloques quelqu'un",
          a: "L'amitié se termine, et ses demandes et messages sont refusés. La personne n'est pas prévenue, et ton historique de conversation reste.",
        },
        unblock: {
          q: "Si tu débloques quelqu'un",
          a: "Ton amitié ne reprend pas. Envoie une nouvelle demande si tu le souhaites.",
        },
        friendLimit: {
          q: "Combien d'amis tu peux avoir",
          a: "La limite est haute : Yappers gère jusqu'à 16 384 amis. Restaurer une très longue liste prend simplement un peu plus de temps.",
        },
        requestBudget: {
          q: "Si tu envoies beaucoup de demandes d'ami",
          a: "Un compte peut en envoyer environ 200 par heure. Un nouveau compte commence plus bas et obtient davantage avec le temps. Personne n'a de limite pour recevoir des demandes.",
        },
        requestExpiry: {
          q: "Si une demande d'ami reste sans réponse",
          a: "Une demande venant de quelqu'un avec qui tu n'es pas connecté expire après 30 jours si personne n'y répond. Tu peux en envoyer une nouvelle à tout moment.",
        },
        requestPreparing: {
          q: "Si une demande affiche Préparation de la demande",
          a: "Ton appareil fait un peu de travail pour montrer que la demande n'est pas du spam. Cela peut prendre plus de temps quand beaucoup de gens s'inscrivent. Garde la boîte de dialogue ouverte jusqu'à la fin.",
        },
        groupSize: {
          q: "Combien de personnes tient un groupe",
          a: "Un groupe accueille jusqu'à 1 000 personnes. Pour une communauté plus grande, utilise un Space.",
        },
        ignored: {
          q: "Si tu ignores une demande d'ami",
          a: "Ignorer masque la demande et classe silencieusement les nouvelles demandes de cette personne pendant 7 jours. Tu peux encore l'accepter depuis la liste Ignorées, ou la retirer pour qu'elle puisse redemander.",
        },
        perSender: {
          q: "Si une personne t'envoie sans arrêt des demandes",
          a: "Ta boîte aux lettres accepte jusqu'à 6 demandes par heure de la même personne, ou 32 via ton lien d'invitation ; au-delà, elles sont refusées jusqu'à l'heure suivante. Chaque expéditeur est compté séparément, donc un spammeur ne bloque jamais les autres.",
        },
        strikes: {
          q: "Si tu envoies des demandes trop vite",
          a: "Dépasser la limite ou fausser la vérification anti-spam ajoute un avertissement. Chaque avertissement divise par deux ta limite horaire de demandes pour le reste de la journée UTC, jusqu'à une seule ; une demande honnête sous le seuil de travail est seulement ignorée.",
        },
        friendCode: {
          q: "Si un code d'ami cesse de fonctionner",
          a: "Un code d'ami court dure 24 heures et change chaque jour. Ton code permanent ou ton QR fonctionne jusqu'à ce que tu le changes.",
        },
        safetyWords: {
          q: "Si tu veux être sûr qu'un ami est bien lui",
          a: "Ouvre son profil et choisis Vérifier les mots de sécurité. Compare les deux rangées de six mots en personne ou en appel. Si elles correspondent, personne n'a échangé la clé de son compte ; sinon, ne fais pas confiance à cette conversation et vérifie comment tu as obtenu son code.",
        },
      },
    },
    spaces: {
      title: "Spaces",
      entries: {
        removed: {
          q: "Si quelqu'un est retiré d'un Space",
          a: "La personne perd l'accès à ses salons, et les invitations ou liens d'adhésion qu'elle a créés cessent de fonctionner. Une nouvelle invitation lui permet de revenir.",
        },
        banned: {
          q: "Si quelqu'un est banni",
          a: "La personne ne peut pas revenir tant que son bannissement n'est pas levé, et les invitations qu'elle a créées auparavant cessent de fonctionner.",
        },
        afterRemoval: {
          q: "Juste après un retrait",
          a: "Les nouveaux messages lui deviennent inaccessibles dès qu'un admin est en ligne, généralement en 10 minutes. D'ici là, le salon affiche un avis.",
        },
        joinHistory: {
          q: "Quand tu rejoins un Space",
          a: "Choisis combien d'historique charger : 7, 30 ou 90 jours, ou tout. Certains Spaces ne montrent aux nouveaux membres que ce qui est envoyé après leur arrivée.",
        },
        joinEdge: {
          q: "Si tu vois des messages d'un peu avant ton arrivée",
          a: "Les horloges des appareils peuvent différer un peu : une adhésion peut donc inclure jusqu'à 5 minutes avant.",
        },
        roles: {
          q: "S'il manque une option dans un Space",
          a: "C'est ton rôle qui décide. Utiliser la table de sons, gérer les sons, gérer les expressions, installer des applis et faire miroir sont des permissions distinctes qu'un admin peut donner.",
        },
        mirror: {
          q: "Si tu fais miroir d'un Space",
          a: "Cet appareil garde l'historique et les fichiers du Space et les partage avec les membres pendant que Yappers tourne.",
        },
        leave: {
          q: "Si tu quittes un Space",
          a: "Tu perds l'accès à ses salons. Seule une nouvelle invitation te permet de revenir.",
        },
        memberLimit: {
          q: "Si un Space devient très grand",
          a: "Un Space accueille jusqu'à 5 000 membres, et un groupe jusqu'à 1 000. Pour une communauté plus grande, répartis-la sur plusieurs Spaces.",
        },
        joinPolicy: {
          q: "Si un lien de Space ne te laisse pas entrer",
          a: "Un Space peut être sur invitation, demander à un membre d'approuver chaque adhésion par lien, ou laisser entrer toute personne avec le lien. Les liens peuvent aussi expirer, avoir une limite d'utilisation ou demander une approbation ; demande un lien neuf à un membre.",
        },
        ownership: {
          q: "Si le propriétaire transmet un Space",
          a: "Le Space ne change de mains que lorsque la personne choisie accepte. Si deux personnes acceptent en même temps, il n'a pas de propriétaire jusqu'à ce que toutes sauf une se retirent.",
        },
        mirrorLimit: {
          q: "Si tu changes la limite de stockage d'un miroir",
          a: "Un Space en miroir garde les fichiers jusqu'à 25 Go par défaut ; tu peux choisir 1 Go ou plus, ou illimité. Un appareil peut faire miroir de 256 Spaces au maximum, et seulement pendant que Yappers tourne.",
        },
        spaceCap: {
          q: "Si tu atteins la limite du répertoire des Spaces",
          a: "Le répertoire des Spaces d'un compte contient jusqu'à 1 024 Spaces à la fois. Quand il est plein, créer ou rejoindre un autre Space est refusé ; quitte d'abord un Space. Les Spaces que tu n'as pas ouverts depuis longtemps dorment en arrière-plan et ne coûtent presque rien.",
        },
      },
    },
    apps: {
      title: "Mini-applis",
      entries: {
        sealed: {
          q: "À quoi une mini-appli peut accéder",
          a: "Les mini-applis tournent dans une vue scellée sans accès à Internet. Ne saisis jamais tes mots de récupération dedans.",
        },
        appRoom: {
          q: "Ce qu'est une salle d'appli",
          a: "Un salon de Space qui fait tourner une mini-appli pour tout le monde. Une personne qui peut installer des applis la choisit.",
        },
        appChange: {
          q: "Si l'appli de la salle change",
          a: "Mettre à jour conserve les données de tout le monde. Remplacer repart de zéro, donc ce que chacun a fait avant n'apparaît plus.",
        },
        ledger: {
          q: "Si une salle est un registre",
          a: "Chaque mise à jour est conservée avec son auteur et son heure. Personne ne peut retirer les mises à jour passées ni relancer l'appli.",
        },
        appArriving: {
          q: "Si l'appli d'une salle est encore en route",
          a: "Chaque appareil vérifie que le fichier de l'appli correspond à celui qui a été défini, pour que tout le monde fasse tourner la même. Elle arrive avec la salle.",
        },
        live: {
          q: "Sessions en direct",
          a: "Les sessions en direct fonctionnent dans les messages privés et les salles d'appli. Tu ne peux pas en rejoindre une pendant un appel, et une session pleine n'accepte personne d'autre.",
        },
        removeApp: {
          q: "Si tu retires une appli d'une conversation",
          a: "L'appli et ce qu'elle a enregistré sont supprimés uniquement sur cet appareil. Le message reste, et les autres gardent leur copie.",
        },
        lostAccess: {
          q: "Si quelqu'un est retiré ou perd une permission",
          a: "La personne ne peut plus envoyer de nouvelles mises à jour, mais les anciennes restent, comme les messages. Une mise à jour qui a croisé le changement peut rester sur les appareils qui l'ont déjà appliquée. Pour vider une salle, remplace son appli.",
        },
        polls: {
          q: "Si tu crées un sondage",
          a: "Un sondage a 2 à 10 options, une question de 300 caractères et des options de 80 caractères. Les votes peuvent être changés ou retirés, et chaque personne a un vote actuel.",
        },
        appSize: {
          q: "Si une mini-appli est trop grande",
          a: "Un fichier de mini-appli peut faire jusqu'à 10 Mio. Les plus gros sont refusés avant d'être ajoutés.",
        },
        asksForWords: {
          q: "Si une mini-appli te demande tes mots de récupération",
          a: "C'est une arnaque. Une mini-appli n'a jamais besoin de tes mots de récupération, de ton mot de passe ou de tes données bancaires. Ferme-la et signale-la à la personne qui l'a envoyée.",
        },
      },
    },
    media: {
      title: "Appels, sons et GIF",
      entries: {
        soundboard: {
          q: "Limites de la table de sons",
          a: "Un Space contient jusqu'à 48 sons, de 5 secondes maximum chacun. Tu peux baisser ou couper les sons d'une personne.",
        },
        windowShare: {
          q: "Si une fenêtre partagée saccade",
          a: "Une fenêtre couverte ou réduite se met à jour lentement. Garde-la visible, ou partage tout ton écran.",
        },
        gifs: {
          q: "D'où viennent les GIF",
          a: "Les GIF se chargent directement depuis GIPHY, qui voit donc ton adresse IP. En mode privé, Yappers demande d'abord, et les GIF reçus attendent que tu appuies dessus.",
        },
        stickers: {
          q: "Pourquoi les stickers se chargent tout seuls",
          a: "Les stickers viennent de tes amis et de tes Spaces, pas d'un autre service : ils se téléchargent donc tout seuls.",
        },
        callSize: {
          q: "Si un appel devient très grand",
          a: "Un appel accueille jusqu'à 75 personnes. La vidéo et le partage d'écran utilisent le même appel.",
        },
        callRing: {
          q: "Si un appel reste sans réponse",
          a: "Un appel direct sonne 30 secondes ; un appareil abandonne après 15 secondes. Un appel peut durer jusqu'à 24 heures, et Yappers n'enregistre pas les appels.",
        },
      },
    },
    files: {
      title: "Fichiers et photos",
      entries: {
        receivedFile: {
          q: "Si tu reçois un fichier",
          a: "Yappers vérifie le type et les extensions dangereuses, réencode les images et inspecte les archives pour repérer les entrées capables de s'exécuter ou de s'échapper. Ce n'est pas un antivirus : n'ouvre pas les fichiers en lesquels tu n'as pas confiance.",
        },
        photoMetadata: {
          q: "Si tu envoies une photo",
          a: "Yappers retire la localisation et les autres détails cachés des photos, et par défaut des documents, de l'audio et de la vidéo. Si un format ne peut pas être nettoyé, il te le dit et tu décides de l'envoyer ou non.",
        },
      },
    },
    privacy: {
      title: "Confidentialité et comptes",
      entries: {
        privateMode: {
          q: "Ce que change le mode privé",
          a: "Tout passe par des relais, donc les personnes à qui tu parles ne voient pas ton adresse réseau. Les relais la voient, mais jamais tes messages. Les appels et partages d'écran peuvent perdre en qualité, et les aperçus et notifications de réveil sont désactivés au départ.",
        },
        accounts: {
          q: "Si tu as plusieurs comptes",
          a: "Un compte est ouvert à la fois ; les autres te notifient quand même, et leurs messages attendent jusqu'à 30 jours. Les comptes protégés par un mot de passe d'appli ne reçoivent que des notifications push.",
        },
        sharing: {
          q: "Si un compte que tu n'utilises pas continue de partager",
          a: "Avec Notifications et partage, il garde ses Spaces et ses fichiers disponibles pour les autres. Il se met en pause sur batterie ou réseau limité, et les personnes de tes Spaces peuvent voir que ces comptes partagent un appareil.",
        },
        inactiveModes: {
          q: "Si tu gardes un compte inutilisé connecté",
          a: "Par défaut, il tourne en arrière-plan pour les messages, les appels et les notifications. Notifications et partage sert aussi ses Spaces et ses fichiers ; Désactivé ne laisse que les notifications push. Sur un téléphone, seul le compte ouvert tourne.",
        },
        appLock: {
          q: "Si tu verrouilles Yappers",
          a: "Avec un mot de passe d'appli, Yappers démarre verrouillé et rien ne se connecte avant que tu le déverrouilles. Le verrouiller ensuite laisse la synchro, les appels et les transferts tourner, mais les notifications cessent d'afficher du contenu.",
        },
      },
    },
    privacyServers: {
      title: "Confidentialité et serveurs",
      entries: {
        serversSee: {
          q: "Si tu te demandes ce que voient les serveurs de Yappers",
          a: "Les relais voient les connexions, les adresses et les horaires, mais pas les messages ni les fichiers. La boîte aux lettres voit les détails d'enveloppe comme la taille et l'heure, pas le contenu. Le service de notifications voit le jeton de ton appareil et si un message ou un appel attend.",
        },
        standardPrivate: {
          q: "Si tu compares les modes Standard et Privé",
          a: "Standard tente une connexion directe, qui montre ton adresse réseau à l'autre appareil. Privé évite les chemins publics et ne partage que les adresses locales de ton propre Wi-Fi ; tout le reste passe par des relais de confiance.",
        },
        publicFallback: {
          q: "Si nos relais sont injoignables",
          a: "En mode Standard, Yappers attend 45 secondes, vérifie ses propres relais et, si aucun ne répond, emprunte des relais publics en dernier recours. Il les quitte dès qu'un de ses relais répond. Le mode privé ne les utilise jamais.",
        },
        ownRelay: {
          q: "Si tu fais tourner ton propre relais",
          a: "Tu peux ajouter jusqu'à trois relais personnels et les utiliser à la place de ceux par défaut. Un relais suggéré par un Space n'est utilisé qu'après que tu as fait confiance à ce Space.",
        },
      },
    },
    limits: {
      title: "Limites",
      entries: {
        messageLength: {
          q: "Si un message est très long",
          a: "Un message peut contenir jusqu'à 4 000 caractères, légendes et modifications comprises. Le texte plus long est refusé avant l'envoi.",
        },
        fileSize: {
          q: "Si un fichier est très gros",
          a: "Un fichier peut faire jusqu'à 64 Gio. Yappers le découpe en morceaux chiffrés de 1 Mio et vérifie chaque morceau pendant le téléchargement.",
        },
        messageRate: {
          q: "Si tu envoies des messages très vite",
          a: "Dans un salon de Space, une personne peut envoyer 5 nouveaux messages en 5 secondes. Le mode lent peut être plus strict.",
        },
      },
    },
    startup: {
      title: "Démarrage et heure",
      entries: {
        startFresh: {
          q: "Si Yappers ne peut pas lire ses données",
          a: "Démarrer à neuf met les anciennes données de côté et ne les supprime jamais. Tu pourras récupérer ce qui est lisible plus tard, et supprimer l'ancien dossier quand tu auras fini.",
        },
        newerData: {
          q: "Si une version plus récente de Yappers a écrit tes données",
          a: "Mets l'appli à jour pour les ouvrir. Démarrer à neuf met ces données de côté.",
        },
        clock: {
          q: "Si l'horloge de ton appareil est fausse",
          a: "Des appareils à plus de 5 minutes d'écart ne peuvent pas s'associer, et d'autres étapes peuvent échouer. Active la date et l'heure automatiques.",
        },
      },
    },
  },
};
