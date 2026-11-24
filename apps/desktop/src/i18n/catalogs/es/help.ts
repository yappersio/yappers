// Settings > Help: "if X happens, then Y" answers for the situations that follow from how
// Yappers works (no central server, a mailbox for direct messages, Spaces shared between
// members' devices, several devices per account, friend and file backups). Each topic is
// one group of the page; each entry is one question (`q`) and its short answer (`a`).
// Every answer is checked against the app's behaviour; see `help.test.ts` for the shape rules.

export const helpMessages = {
  title: "Ayuda",
  description: "Qué pasa en situaciones habituales y qué puedes hacer.",
  topics: {
    messages: {
      title: "Mensajes sin conexión",
      entries: {
        friendOffline: {
          q: "Si tu amigo está sin conexión",
          a: "Tu mensaje espera en su buzón hasta 30 días y llega cuando abre Yappers. Tu copia se queda en tu dispositivo y Yappers sigue intentándolo mientras está abierto.",
        },
        youAway: {
          q: "Si has estado fuera un tiempo",
          a: "Los mensajes directos que te envían esperan en tu buzón hasta 30 días. Los mensajes de Space vienen de los miembros que están en línea cuando vuelves.",
        },
        spaceQuiet: {
          q: "Si no hay nadie más en línea en un Space",
          a: "Los mensajes de Space viajan entre los dispositivos de los miembros, sin ningún servidor entre ellos. Los nuevos te llegan cuando se conecta un miembro que los tiene. Un dispositivo configurado como espejo del Space los mantiene disponibles.",
        },
        mailboxFull: {
          q: "Si un buzón dice que está lleno",
          a: "Solo ves \"El buzón está lleno.\" cuando ese servidor realmente se ha quedado sin espacio, no porque se hayan registrado muchas personas. Espera a que su operador libere espacio o cambia de buzón en Ajustes.",
        },
        selfHostedPush: {
          q: "Si usas tu propio servidor de buzón",
          a: "Las notificaciones push también funcionan con él. Tu servidor se presenta al servicio push con un mensaje que firma, así nadie tiene que añadirlo a una lista. Una notificación push nunca lleva el contenido del mensaje.",
        },
        wake: {
          q: "Si llega una notificación push",
          a: "Solo dice que hay un mensaje o una llamada esperando. No lleva remitente, texto, número de mensajes sin leer ni enlace; Yappers busca la copia en tu buzón y la abre en tu dispositivo.",
        },
        delivery: {
          q: "Si un mensaje dice Enviado pero no Entregado",
          a: "Enviado significa que tu buzón aceptó la copia o que una conexión directa la aceptó. Entregado significa que uno de sus dispositivos confirmó que llegó. Leído viene de un recibo del buzón; un recibo directo de un amigo no tiene Leído.",
        },
        editDelete: {
          q: "Si editas o eliminas un mensaje",
          a: "Una edición reemplaza el texto para todos y gana la edición más reciente. Eliminar quita el mensaje también en el otro lado cuando el cambio llega, aunque un dispositivo que ya lo tiene puede conservarlo hasta entonces.",
        },
      },
    },
    devices: {
      title: "Dispositivos",
      entries: {
        addDevice: {
          q: "Si añades un dispositivo nuevo",
          a: "Muestra un código en un dispositivo con sesión iniciada: un teléfono escanea el QR, un ordenador escribe el código corto. El código funciona una vez y caduca a los 5 minutos. Después el dispositivo nuevo se pone al día por su cuenta.",
        },
        wordsDiffer: {
          q: "Si las cuatro palabras no coinciden",
          a: "Elige \"No coinciden\". Puede que otra persona haya visto tu código. Empieza de nuevo con otro código y mantenlo fuera de las pantallas compartidas y las fotos.",
        },
        removeDevice: {
          q: "Si quitas un dispositivo",
          a: "Se cierra su sesión y deja de recibir mensajes nuevos, pero no puede borrar lo que ya tiene. Para quitar dispositivos hace falta la administración de la cuenta, que activas con tus palabras de recuperación.",
        },
        readSync: {
          q: "Si lees un chat en un dispositivo",
          a: "Tus otros dispositivos también lo muestran como leído y sus notificaciones se borran allí, incluso en un dispositivo que estaba sin conexión en ese momento. Eso cubre tus 128 canales más recientes; los antiguos se ponen al día cuando tus dispositivos se encuentran.",
        },
        longOffline: {
          q: "Si un dispositivo ha estado sin conexión mucho tiempo",
          a: "Se pone al día desde tus otros dispositivos, tu buzón y los miembros del Space cuando vuelve. Tras 30 días sin verse aparece como inactivo, pero aún puede leer mensajes nuevos hasta que lo quites.",
        },
        deviceLimit: {
          q: "Si añades un dispositivo número 33",
          a: "Una cuenta puede tener 32 dispositivos activos a la vez. Quita uno que ya no uses antes de emparejar otro; el dispositivo antiguo no puede borrar lo que ya tiene.",
        },
        removeCleanup: {
          q: "Si quitas un dispositivo, ¿puedes borrar lo que envió?",
          a: "Quitarlo evita que reciba nada nuevo, pero no puede borrar lo que ya guarda. El diálogo puede borrar los mensajes que envió en la última hora, día o semana, para todos, en tandas espaciadas.",
        },
        historyMissing: {
          q: "Si un dispositivo nuevo no muestra mensajes antiguos",
          a: "El historial de mensajes vive en los dispositivos, no en un servidor, así que un dispositivo nuevo sin otro dispositivo en línea empieza vacío. En un chat, Solicitar historial pide a ese amigo que comparta su copia; lo aprueba una vez y el acceso dura 7 días.",
        },
      },
    },
    backup: {
      title: "Copia de seguridad y recuperación",
      entries: {
        recoveryWords: {
          q: "Tus palabras de recuperación",
          a: "Cualquiera que tenga tus 12 o 24 palabras controla tu cuenta, así que mantenlas privadas y sin conexión. Escribirlas en un teclado turco también funciona.",
        },
        buddies: {
          q: "Qué hace un compañero de copia de seguridad",
          a: "Un amigo de confianza guarda una copia cifrada de tus amigos, Spaces y ajustes, y tú guardas la suya. Ninguno de los dos puede leer la copia del otro, y los mensajes no están en ella. Si nadie comprueba tu copia durante 14 días, Yappers te avisa.",
        },
        restoreWords: {
          q: "Si restauras con tus palabras de recuperación",
          a: "Las palabras recuperan tu cuenta. Los amigos, Spaces y ajustes vienen de otro dispositivo, de la copia de un amigo de confianza o de un archivo de copia de seguridad.",
        },
        startEmpty: {
          q: "Si eliges Empezar de cero",
          a: "Entras en la cuenta de inmediato. Tus amigos conservan tu copia antigua por ahora, y las copias de este dispositivo esperan hasta que decidas qué hacer con él.",
        },
        replaceEarlier: {
          q: "Si Yappers pide reemplazar tu copia de seguridad anterior",
          a: "Tus amigos aún guardan la copia de antes de la restauración. Reemplazarla la borra, y lo que solo esté en ella se pierde para siempre, así que Yappers pregunta primero.",
        },
        noBackup: {
          q: "Si restauras sin ninguna copia de seguridad",
          a: "Los amigos que tenías antes del último inicio de Yappers en tu dispositivo antiguo te encuentran de nuevo cuando abren Yappers en los próximos 7 días: en aproximadamente un minuto, o hasta 6 minutos si su app ya estaba abierta. Un amigo añadido después puede necesitar una solicitud nueva.",
        },
        noBackupSpaces: {
          q: "Si restauras sin copia de seguridad, ¿qué pasa con tus Spaces?",
          a: "Vuelven por su cuenta: desde un registro guardado en tu buzón, desde amigos cuando te reconectas o desde una copia cifrada en un directorio público. Cada uno aparece como posible hasta que el Space confirma que sigues siendo miembro.",
        },
        restoreServersDown: {
          q: "Si los servidores de Yappers no funcionan durante una restauración",
          a: "Los amigos aún pueden recuperar tus Spaces cuando te reconectas. La copia del directorio público dura unas 2 horas y la actualiza uno de tus dispositivos en línea. En modo privado solo se envía por las retransmisiones propias de Yappers.",
        },
        fileBackup: {
          q: "Si usas un archivo de copia de seguridad",
          a: "Exportar copia guarda una copia cifrada de tus amigos, Spaces, bloqueos y perfil. Importarla añade lo que falta y toma los ajustes del archivo, a menos que sea más antiguo que tu copia más reciente.",
        },
        restoreMessages: {
          q: "Si restauras con tus palabras, ¿vuelven los mensajes?",
          a: "Las palabras restauran tu cuenta, no tus chats. Los mensajes solo vuelven si otro dispositivo, un amigo que comparte el historial o un miembro del Space aún los tiene; un archivo de copia de seguridad no contiene ninguno.",
        },
        backupSize: {
          q: "Si te preguntas cuánto ocupa una copia de seguridad",
          a: "Un archivo de copia de seguridad ocupa como máximo 16 MiB. Contiene amigos, Spaces, bloqueos, perfil y ajustes, nunca mensajes ni adjuntos, y se rellena para que su tamaño no revele cuántos tienes.",
        },
        buddyMutual: {
          q: "Si un amigo quiere guardar tu copia de seguridad",
          a: "Cada uno tiene que confiar en el otro: la confianza en un solo sentido solo intercambia declaraciones y no mueve ningún archivo. Al comprobarlo, tu compañero demuestra que guarda la copia exacta.",
        },
        revealWords: {
          q: "Si muestras tus palabras de recuperación",
          a: "Yappers pide tu contraseña de la app o, si no has configurado una, la confirmación de tu propio dispositivo. Una página web o un uso compartido de pantalla no puede aprobarlo.",
        },
      },
    },
    people: {
      title: "Amigos y bloqueos",
      entries: {
        block: {
          q: "Si bloqueas a alguien",
          a: "La amistad termina y se rechazan sus solicitudes y mensajes. No se le avisa, y tu historial de chat se conserva.",
        },
        unblock: {
          q: "Si desbloqueas a alguien",
          a: "La amistad no se recupera sola. Envía una solicitud nueva si quieres ser su amigo.",
        },
        friendLimit: {
          q: "Cuántos amigos puedes tener",
          a: "No hay un límite pequeño: Yappers admite hasta 16.384 amigos. Restaurar una lista muy larga simplemente tarda un poco más.",
        },
        requestBudget: {
          q: "Si envías muchas solicitudes de amistad",
          a: "Una cuenta puede enviar unas 200 por hora. Una cuenta nueva empieza con menos y obtiene más a medida que envejece. Nadie tiene límite para recibir solicitudes.",
        },
        requestExpiry: {
          q: "Si una solicitud de amistad queda sin respuesta",
          a: "Una solicitud de alguien con quien no estás conectado caduca a los 30 días si nadie la responde. Puedes enviar otra cuando quieras.",
        },
        requestPreparing: {
          q: "Si una solicitud dice Preparando solicitud",
          a: "Tu dispositivo hace un pequeño trabajo para demostrar que la solicitud no es spam. Puede tardar más cuando se registran muchas personas. Mantén el diálogo abierto hasta que termine.",
        },
        groupSize: {
          q: "Cuántas personas caben en un grupo",
          a: "Un grupo admite hasta 1.000 personas. Para una comunidad más grande, usa un Space.",
        },
        ignored: {
          q: "Si ignoras una solicitud de amistad",
          a: "Ignorarla oculta la solicitud y archiva en silencio las nuevas solicitudes de esa persona durante 7 días. Aún puedes aceptarla desde la lista de ignorados, o quitarla para que pueda volver a preguntar.",
        },
        perSender: {
          q: "Si una persona te envía solicitudes sin parar",
          a: "Tu buzón acepta hasta 6 solicitudes por hora de la misma persona, o 32 por tu enlace de invitación; las demás se rechazan hasta la hora siguiente. Cuenta a cada remitente por separado, así un spammer nunca impide que los demás te contacten.",
        },
        strikes: {
          q: "Si envías solicitudes demasiado rápido",
          a: "Superar el límite o falsificar la comprobación de spam añade una amonestación. Cada amonestación reduce a la mitad tu límite de solicitudes por hora durante el resto del día UTC, hasta una; una solicitud honesta por debajo del nivel de trabajo solo se descarta.",
        },
        friendCode: {
          q: "Si un código de amigo deja de funcionar",
          a: "Un código de amigo corto dura 24 horas y cambia a diario. Tu código permanente o QR funciona hasta que lo cambies.",
        },
        safetyWords: {
          q: "Si quieres estar seguro de que un amigo es quien dice ser",
          a: "Abre su perfil y elige Verificar palabras de seguridad. Compara ambas filas de seis palabras en persona o en una llamada. Si coinciden, nadie cambió la clave de su cuenta; si no, no confíes en ese chat y comprueba cómo conseguiste su código.",
        },
      },
    },
    spaces: {
      title: "Spaces",
      entries: {
        removed: {
          q: "Si alguien es expulsado de un Space",
          a: "Pierde el acceso a sus canales, y las invitaciones o enlaces para unirse que creó dejan de funcionar. Una invitación nueva le permite volver a unirse.",
        },
        banned: {
          q: "Si alguien es baneado",
          a: "No puede volver a unirse hasta que se le readmita, y las invitaciones que creó antes dejan de funcionar.",
        },
        afterRemoval: {
          q: "Justo después de una expulsión",
          a: "Los mensajes nuevos se le ocultan en cuanto un administrador está en línea, normalmente en 10 minutos. Hasta entonces, el canal muestra un aviso.",
        },
        joinHistory: {
          q: "Cuando te unes a un Space",
          a: "Elige cuánto historial cargar: 7, 30 o 90 días, o todo. Algunos Spaces muestran a los miembros nuevos solo lo que se envía después de unirse.",
        },
        joinEdge: {
          q: "Si ves mensajes de justo antes de unirte",
          a: "Los relojes de los dispositivos pueden diferir un poco, así que una unión puede incluir hasta 5 minutos anteriores.",
        },
        roles: {
          q: "Si falta una opción en un Space",
          a: "Lo decide tu rol. Usar el panel de sonidos, gestionar sonidos, gestionar expresiones, instalar apps y hacer de espejo son permisos separados que un administrador puede dar.",
        },
        mirror: {
          q: "Si haces de espejo de un Space",
          a: "Este dispositivo guarda el historial y los archivos del Space y los comparte con los miembros mientras Yappers está en marcha.",
        },
        leave: {
          q: "Si sales de un Space",
          a: "Pierdes el acceso a sus canales. Solo una invitación nueva te permite volver a entrar.",
        },
        memberLimit: {
          q: "Si un Space se hace muy grande",
          a: "Un Space admite hasta 5.000 miembros, y un grupo hasta 1.000. Para una comunidad mayor, divídela en más de un Space.",
        },
        joinPolicy: {
          q: "Si un enlace de Space no te deja entrar",
          a: "Un Space puede ser solo por invitación, pedir a un miembro que apruebe cada unión por enlace, o dejar entrar a cualquiera con el enlace. Los enlaces también pueden caducar, tener un límite de usos o necesitar aprobación; pide uno nuevo a un miembro.",
        },
        ownership: {
          q: "Si el propietario cede un Space",
          a: "El Space solo cambia cuando la persona elegida acepta. Si dos personas aceptan a la vez, se queda sin propietario hasta que todas menos una se echen atrás.",
        },
        mirrorLimit: {
          q: "Si cambias el límite de almacenamiento de un espejo",
          a: "Un Space espejado guarda archivos de hasta 25 GB por defecto; puedes poner 1 GB o más, o ilimitado. Un dispositivo puede hacer de espejo de hasta 256 Spaces, y solo mientras Yappers está en marcha.",
        },
        spaceCap: {
          q: "Si llegas al límite del directorio de Spaces",
          a: "El directorio de Spaces de una cuenta admite hasta 1.024 Spaces a la vez. Cuando está lleno, se rechaza crear otro o unirse a uno; sal de un Space primero. Los Spaces que no has abierto en un tiempo duermen en segundo plano y apenas consumen recursos.",
        },
      },
    },
    apps: {
      title: "Miniapps",
      entries: {
        sealed: {
          q: "A qué puede acceder una miniapp",
          a: "Las miniapps se ejecutan en una vista sellada sin acceso a internet. Nunca escribas tus palabras de recuperación en una.",
        },
        appRoom: {
          q: "Qué es una sala de apps",
          a: "Un canal de Space que ejecuta una miniapp para todos los que están en él. La elige alguien que puede instalar apps.",
        },
        appChange: {
          q: "Si la app de la sala cambia",
          a: "Actualizar conserva los datos de todos. Reemplazar empieza la app de cero, así que lo que todos hicieron antes deja de mostrarse.",
        },
        ledger: {
          q: "Si una sala es un registro",
          a: "Cada actualización se conserva con quién la envió y cuándo. Nadie puede quitar actualizaciones pasadas ni empezar la app de nuevo.",
        },
        appArriving: {
          q: "Si la app de una sala aún está en camino",
          a: "Cada dispositivo comprueba que el archivo de la app coincide con el que se configuró, así todos ejecutan la misma app. Llega con la sala.",
        },
        live: {
          q: "Sesiones en directo",
          a: "Las sesiones en directo funcionan en mensajes directos y salas de apps. No puedes unirte a una mientras estás en una llamada, y una sesión llena no admite a nadie más.",
        },
        removeApp: {
          q: "Si quitas una app de un chat",
          a: "La app y lo que guardó se borran solo en este dispositivo. El mensaje se queda, y los demás conservan su copia.",
        },
        lostAccess: {
          q: "Si alguien es expulsado o pierde un permiso",
          a: "No puede enviar actualizaciones nuevas, pero las anteriores se quedan, como los mensajes. Una actualización que cruzó el cambio puede quedarse en los dispositivos que ya la aplicaron. Para vaciar una sala, reemplaza su app.",
        },
        polls: {
          q: "Si creas una encuesta",
          a: "Una encuesta tiene de 2 a 10 opciones, una pregunta de 300 caracteres y opciones de 80 caracteres. Los votos se pueden cambiar o retirar, y cada persona tiene un voto actual.",
        },
        appSize: {
          q: "Si una miniapp es demasiado grande",
          a: "Un archivo de miniapp puede ocupar hasta 10 MiB. Los más grandes se rechazan antes de añadirse.",
        },
        asksForWords: {
          q: "Si una miniapp te pide tus palabras de recuperación",
          a: "Es una estafa. Una miniapp nunca necesita tus palabras de recuperación, tu contraseña ni los datos de tu tarjeta. Ciérrala e infórmalo a la persona que la envió.",
        },
      },
    },
    media: {
      title: "Llamadas, sonidos y GIF",
      entries: {
        soundboard: {
          q: "Límites del panel de sonidos",
          a: "Un Space admite hasta 48 sonidos, de hasta 5 segundos cada uno. Puedes bajar o silenciar los sonidos de una persona.",
        },
        windowShare: {
          q: "Si una ventana compartida se ve a trompicones",
          a: "Una ventana tapada o minimizada se actualiza despacio. Mantenla visible o comparte toda la pantalla.",
        },
        gifs: {
          q: "De dónde vienen los GIF",
          a: "Los GIF se cargan directamente desde GIPHY, así que GIPHY ve tu dirección IP. En modo privado Yappers pregunta primero, y los GIF que recibes esperan hasta que los tocas.",
        },
        stickers: {
          q: "Por qué los stickers se cargan solos",
          a: "Los stickers vienen de tus amigos y Spaces, no de otro servicio, así que se descargan solos.",
        },
        callSize: {
          q: "Si una llamada se hace muy grande",
          a: "Una llamada admite hasta 75 personas. El vídeo y el uso compartido de pantalla usan la misma llamada.",
        },
        callRing: {
          q: "Si una llamada no se responde",
          a: "Una llamada directa suena durante 30 segundos; la llamada a un dispositivo se corta a los 15 segundos. Una llamada puede durar hasta 24 horas, y Yappers no graba llamadas.",
        },
      },
    },
    files: {
      title: "Archivos y fotos",
      entries: {
        receivedFile: {
          q: "Si recibes un archivo",
          a: "Yappers comprueba el tipo y las extensiones peligrosas, recodifica las imágenes y revisa los archivos comprimidos en busca de entradas que puedan ejecutarse o escapar. No es un antivirus, así que no abras archivos en los que no confíes.",
        },
        photoMetadata: {
          q: "Si envías una foto",
          a: "Yappers quita la ubicación y otros detalles ocultos de las fotos y, por defecto, de los documentos, el audio y el vídeo. Si un formato no se puede limpiar, te avisa y tú decides si enviarlo.",
        },
      },
    },
    privacy: {
      title: "Privacidad y cuentas",
      entries: {
        privateMode: {
          q: "Qué cambia el modo privado",
          a: "Todo pasa por retransmisiones, así que las personas con las que hablas no ven tu dirección de red. Las retransmisiones la ven, pero nunca tus mensajes. Las llamadas y el uso compartido de pantalla pueden perder calidad, y las vistas previas y las notificaciones push empiezan desactivadas.",
        },
        accounts: {
          q: "Si tienes más de una cuenta",
          a: "Solo hay una cuenta abierta a la vez; las demás te avisan igualmente y sus mensajes esperan hasta 30 días. Las cuentas con contraseña de la app solo reciben notificaciones push.",
        },
        sharing: {
          q: "Si una cuenta que no usas sigue compartiendo",
          a: "Con Avisos y compartir, mantiene sus Spaces y archivos disponibles para los demás. Se pausa con batería o en redes de datos, y quien esté en tus Spaces puede ver que estas cuentas comparten dispositivo.",
        },
        inactiveModes: {
          q: "Si dejas una cuenta sin usar con la sesión iniciada",
          a: "Por defecto se ejecuta en segundo plano para mensajes, llamadas y avisos. Avisos y compartir también sirve sus Spaces y archivos; Desactivado deja solo las notificaciones push. En un teléfono, solo se ejecuta la cuenta abierta.",
        },
        appLock: {
          q: "Si bloqueas Yappers",
          a: "Con una contraseña de la app, Yappers arranca bloqueado y nada se conecta hasta que lo desbloqueas. Si lo bloqueas más tarde, la sincronización, las llamadas y las transferencias siguen, pero las notificaciones dejan de mostrar contenido.",
        },
      },
    },
    privacyServers: {
      title: "Privacidad y servidores",
      entries: {
        serversSee: {
          q: "Si te preguntas qué ven los servidores de Yappers",
          a: "Las retransmisiones ven conexiones, direcciones y tiempos, pero no mensajes ni archivos. El buzón ve datos del sobre como el tamaño y los tiempos, no lo que hay dentro. El servicio push ve el token de tu dispositivo y si hay un mensaje o una llamada esperando.",
        },
        standardPrivate: {
          q: "Si comparas el modo Estándar y el privado",
          a: "Estándar intenta una conexión directa, que muestra tu dirección de red al otro dispositivo. Privado evita las rutas públicas y solo comparte direcciones locales en tu propia Wi-Fi; todo lo demás pasa por retransmisiones en las que confías.",
        },
        publicFallback: {
          q: "Si nuestras retransmisiones no están accesibles",
          a: "En modo Estándar Yappers espera 45 segundos, comprueba sus propias retransmisiones y, si ninguna responde, toma prestadas retransmisiones públicas como último recurso. Las deja en cuanto responde una de las suyas. El modo privado nunca las usa.",
        },
        ownRelay: {
          q: "Si tienes tu propia retransmisión",
          a: "Puedes añadir hasta tres retransmisiones propias y usarlas en lugar de las predeterminadas. Una retransmisión sugerida por un Space solo se usa después de que confíes en ese Space.",
        },
      },
    },
    limits: {
      title: "Límites",
      entries: {
        messageLength: {
          q: "Si un mensaje es muy largo",
          a: "Un mensaje puede tener hasta 4.000 caracteres, incluidos los textos y las ediciones. El texto más largo se rechaza antes de enviarlo.",
        },
        fileSize: {
          q: "Si un archivo es muy grande",
          a: "Un archivo puede ocupar hasta 64 GiB. Yappers lo divide en piezas cifradas de 1 MiB y comprueba cada pieza mientras se descarga.",
        },
        messageRate: {
          q: "Si envías mensajes muy rápido",
          a: "En un canal de Space, una persona puede enviar 5 mensajes nuevos en 5 segundos. El modo lento puede ser más estricto.",
        },
      },
    },
    startup: {
      title: "Inicio y hora",
      entries: {
        startFresh: {
          q: "Si Yappers no puede leer sus datos",
          a: "Empezar de cero aparta los datos antiguos y nunca los borra. Puedes recuperar lo legible más tarde y eliminar la carpeta antigua cuando termines.",
        },
        newerData: {
          q: "Si una versión más nueva de Yappers escribió tus datos",
          a: "Actualiza la app para abrirlos. Si empiezas de cero, esos datos se apartan.",
        },
        clock: {
          q: "Si el reloj de tu dispositivo va mal",
          a: "Los dispositivos con más de 5 minutos de diferencia no pueden emparejarse, y otros pasos pueden fallar. Activa la fecha y la hora automáticas.",
        },
      },
    },
  },
};
