import type { MessageCatalog } from "../../types";

export const helpMessages: MessageCatalog["help"] = {
  title: "Yardım",
  description: "Sık karşılaşılan durumlarda ne olur, sen ne yapabilirsin.",
  topics: {
    messages: {
      title: "Çevrimdışıyken mesajlar",
      entries: {
        friendOffline: {
          q: "Arkadaşın çevrimdışıysa",
          a: "Mesajın onun posta kutusunda 30 güne kadar bekler ve Yappers'ı açınca ona ulaşır. Kopyası senin cihazında da kalır; Yappers açıkken göndermeyi denemeye devam eder.",
        },
        youAway: {
          q: "Bir süre uzak kaldıysan",
          a: "Sana gelen özel mesajlar posta kutunda 30 güne kadar bekler. Space mesajları, döndüğünde çevrimiçi olan üyelerden gelir.",
        },
        spaceQuiet: {
          q: "Space'te başka kimse çevrimiçi değilse",
          a: "Space mesajları arada sunucu olmadan üyelerin cihazları arasında dolaşır. Yeni mesajlar, onlara sahip bir üye çevrimiçi olunca sana ulaşır. Space'in aynası olan bir cihaz onları hep ulaşılabilir tutar.",
        },
        mailboxFull: {
          q: "Bir posta kutusu dolu diyorsa",
          a: "\"Posta kutusu dolu.\" iletisini yalnızca o sunucunun yeri gerçekten bittiğinde görürsün; çok kişi kaydolduğu için değil. İşletmecisinin yer açmasını bekle ya da Ayarlar'dan posta kutusunu değiştir.",
        },
        selfHostedPush: {
          q: "Kendi posta kutusu sunucunu kullanıyorsan",
          a: "Uyandırma bildirimi onda da çalışır. Sunucun, kendi imzaladığı bir iletiyle bildirim servisine kendini tanıtır; kimsenin onu bir listeye eklemesi gerekmez. Bildirim hiçbir zaman mesaj içeriği taşımaz.",
        },
        wake: {
          q: "Uyandırma bildirimi gelirse",
          a: "Yalnızca bir mesajın ya da aramanın beklediğini söyler. Gönderen, metin, okunmamış sayısı ya da bağlantı taşımaz; Yappers kopyayı posta kutundan alıp cihazında açar.",
        },
        delivery: {
          q: "Bir mesaj Gönderildi ama Teslim edilmedi diyorsa",
          a: "Gönderildi, posta kutunun kopyayı aldığını ya da doğrudan bağlantının ilettiğini gösterir. Teslim edildi, karşı cihazlardan birinin mesajı aldığını doğruladığı anlamına gelir. Okundu posta kutusu makbuzundan gelir; doğrudan arkadaş makbuzunda Okundu yoktur.",
        },
        editDelete: {
          q: "Bir mesajı düzenler ya da silersen",
          a: "Düzenleme metni herkes için değiştirir ve en yeni düzenleme kazanır. Silme, değişiklik ulaşınca mesajı karşı taraftan da kaldırır; ama mesajı zaten almış bir cihaz o ana kadar kopyasını tutabilir.",
        },
      },
    },
    devices: {
      title: "Cihazlar",
      entries: {
        addDevice: {
          q: "Yeni cihaz eklersen",
          a: "Giriş yapılmış bir cihazda kod göster: telefon QR'ı tarar, bilgisayar kısa kodu yazar. Kod bir kez çalışır ve 5 dakikada süresi dolar. Yeni cihaz sonra kendi kendine eşitlenir.",
        },
        wordsDiffer: {
          q: "Dört kelime eşleşmezse",
          a: "\"Farklı\"yı seç. Kodunu başka biri görmüş olabilir. Yeni bir kodla baştan başla; kodu ekran paylaşımına ve fotoğraflara sokma.",
        },
        removeDevice: {
          q: "Bir cihazı kaldırırsan",
          a: "Oturumu kapanır ve yeni mesaj almaz; cihazda zaten olanlar silinmez. Kaldırmak için hesap yönetimi gerekir; onu kurtarma kelimelerinle açarsın.",
        },
        readSync: {
          q: "Bir sohbeti bir cihazda okursan",
          a: "Diğer cihazlarında da okundu görünür ve oradaki bildirimler de temizlenir; o sırada çevrimdışı olan cihazda bile. Bu, en son 128 kanalını kapsar; daha eskiler cihazların buluşunca eşitlenir.",
        },
        longOffline: {
          q: "Bir cihaz uzun süre çevrimdışı kaldıysa",
          a: "Geri gelince diğer cihazlarından, posta kutundan ve Space üyelerinden eşitlenir. 30 gün görülmezse etkin değil görünür, ama sen kaldırana kadar yeni mesajları okuyabilir.",
        },
        deviceLimit: {
          q: "33. cihazı eklersen",
          a: "Bir hesapta aynı anda 32 etkin cihaz olabilir. Başka bir cihaz eşleştirmeden önce artık kullanmadığın birini kaldır; eski cihaz zaten elindekileri silemez.",
        },
        removeCleanup: {
          q: "Bir cihazı kaldırınca gönderdiklerini silebilir misin",
          a: "Kaldırma, cihaza yeni bir şey gelmesini durdurur ama elindekileri silemez. Kaldırma penceresi, son bir saatte, günde ya da haftada gönderdiği mesajları herkesten silmeyi sunar; silme parça parça ilerler.",
        },
        historyMissing: {
          q: "Yeni cihazda eski mesajlar görünmüyorsa",
          a: "Mesaj geçmişi sunucuda değil cihazlarda durur; bu yüzden çevrimiçi başka cihaz yoksa yeni cihaz boş başlar. Bir sohbette Geçmişi iste; arkadaşın kopyasını bir kez onaylar ve erişim 7 gün sürer.",
        },
      },
    },
    backup: {
      title: "Yedek ve kurtarma",
      entries: {
        recoveryWords: {
          q: "Kurtarma kelimelerin",
          a: "12 ya da 24 kelimen kimdeyse hesabın da onun kontrolündedir; onları gizli ve çevrimdışı tut. Türkçe klavyeyle yazman sorun değil.",
        },
        buddies: {
          q: "Güvenilir arkadaş yedeği ne işe yarar",
          a: "Güvendiğin bir arkadaşın, senin arkadaşlarının, Space'lerinin ve ayarlarının şifreli bir kopyasını tutar; sen de onunkini. İkiniz de birbirinizin kopyasını okuyamaz, mesajlar içinde yer almaz. 14 gün kimse kopyanı doğrulamazsa Yappers sana söyler.",
        },
        restoreWords: {
          q: "Kurtarma kelimelerinle geri yüklersen",
          a: "Kelimeler hesabını geri getirir. Arkadaşlar, Space'ler ve ayarlar başka bir cihazından, güvendiğin bir arkadaşının yedeğinden ya da bir yedek dosyasından gelir.",
        },
        startEmpty: {
          q: "Boş başla'yı seçersen",
          a: "Hesaba hemen girersin. Arkadaşların eski yedeğini şimdilik saklar; bu cihazın yedekleri, eski yedekle ne yapacağına karar verene kadar bekler.",
        },
        replaceEarlier: {
          q: "Yappers önceki yedeğini değiştirmek isterse",
          a: "Arkadaşların geri yüklemeden önceki yedeği hâlâ tutuyor. Değiştirirsen o yedek silinir ve yalnızca onda olan her şey kalıcı olarak gider; bu yüzden Yappers önce sorar.",
        },
        noBackup: {
          q: "Hiç yedek olmadan geri yüklersen",
          a: "Eski cihazında Yappers son kez açıldığında arkadaşın olan kişiler, 7 gün içinde Yappers'ı açınca seni yeniden bulur: yaklaşık bir dakikada ya da uygulaması zaten açıksa en fazla 6 dakikada. Ondan sonra eklediğin bir arkadaşa yeni istek göndermen gerekebilir.",
        },
        noBackupSpaces: {
          q: "Yedek olmadan geri yüklersen Space'lerin ne olur",
          a: "Kendiliğinden geri gelirler: posta kutunda tutulan bir kayıttan, yeniden bağlandığında arkadaşlarından ya da herkese açık bir dizindeki şifreli bir kopyadan. Space hâlâ üye olduğunu doğrulayana kadar her biri olası olarak görünür.",
        },
        restoreServersDown: {
          q: "Geri yüklerken Yappers sunucuları kapalıysa",
          a: "Arkadaşların yeniden bağlandığında Space'lerini yine de geri getirebilir. Herkese açık dizindeki kopya yaklaşık 2 saat durur ve çevrimiçi bir cihazın onu tazeler. Gizli modda bu kopya yalnızca Yappers'ın kendi aktarma sunucuları üzerinden gönderilir.",
        },
        fileBackup: {
          q: "Yedek dosyası kullanırsan",
          a: "Yedeği dışa aktar; arkadaşlarının, Space'lerinin, engellediklerinin ve profilinin şifreli bir kopyasını kaydeder. İçe aktarınca eksikler eklenir ve ayarlar dosyadan gelir; dosya en yeni yedeğinden eskiyse ayarların korunur.",
        },
        restoreMessages: {
          q: "Kelimelerle geri yüklersen mesajlar geri gelir mi",
          a: "Kelimeler hesabını geri getirir, sohbetlerini değil. Mesajlar yalnızca başka bir cihazda, geçmişi paylaşan bir arkadaşta ya da bir Space üyesinde varsa geri gelir; yedek dosyasında hiçbiri yoktur.",
        },
        backupSize: {
          q: "Yedeğin ne kadar büyük olduğunu merak edersen",
          a: "Bir yedek dosyası en fazla 16 MiB'dir. Arkadaşlarını, Space'lerini, engellediklerini, profilini ve ayarlarını tutar; mesaj ya da ek içermez. Boyutu, kaç arkadaşın ya da Space'in olduğunu göstermesin diye doldurulur.",
        },
        buddyMutual: {
          q: "Bir arkadaşın yedeğini tutmak isterse",
          a: "Birbirinize güvenmeniz gerekir: tek yönlü güven yalnızca beyan alışverişi yapar, dosya taşınmaz. Kontrol edildiğinde arkadaşın tam kopyayı tuttuğunu kanıtlar.",
        },
        revealWords: {
          q: "Kurtarma kelimelerini gösterirsen",
          a: "Yappers uygulama parolanı ister; parolan yoksa cihazının kendi onayını ister. Bir web sayfası ya da ekran paylaşımı bunu onaylayamaz.",
        },
      },
    },
    people: {
      title: "Arkadaşlar ve engelleme",
      entries: {
        block: {
          q: "Birini engellersen",
          a: "Arkadaşlığınız biter, istekleri ve mesajları reddedilir. Ona haber verilmez; sohbet geçmişin kalır.",
        },
        unblock: {
          q: "Engeli kaldırırsan",
          a: "Yeniden arkadaş olmazsınız. İstersen yeni istek gönder.",
        },
        friendLimit: {
          q: "Kaç arkadaşın olabilir",
          a: "Küçük bir sınır yok: Yappers 16.384 arkadaşa kadar taşır. Çok uzun bir listeyi geri yüklemek yalnızca biraz daha sürer.",
        },
        requestBudget: {
          q: "Çok arkadaşlık isteği gönderirsen",
          a: "Bir hesap saatte yaklaşık 200 istek gönderebilir. Yeni hesap daha azıyla başlar, yaşlandıkça artar. İstek almanın bir sınırı yok.",
        },
        requestExpiry: {
          q: "Bir arkadaşlık isteği cevapsız kalırsa",
          a: "Bağlantın olmayan birinden gelen istek, kimse cevaplamazsa 30 gün sonra sona erer. İstediğin zaman yenisini gönderebilirsin.",
        },
        requestPreparing: {
          q: "İstek hazırlanıyor yazıyorsa",
          a: "Cihazın, isteğin spam olmadığını göstermek için küçük bir iş yapıyor. Çok kişi kaydolurken daha uzun sürebilir. Bitene kadar pencereyi açık tut.",
        },
        groupSize: {
          q: "Bir grupta kaç kişi olabilir",
          a: "Bir grupta 1.000 kişiye kadar olabilir. Daha büyük bir topluluk için Space kullan.",
        },
        ignored: {
          q: "Bir arkadaşlık isteğini yok sayarsan",
          a: "Yok saymak isteği gizler ve o kişinin yeni isteklerini 7 gün boyunca sessizce dosyalar. Yok sayılanlar listesinden yine kabul edebilir ya da kaldırıp yeniden istemesine izin verebilirsin.",
        },
        perSender: {
          q: "Biri sana sürekli istek gönderiyorsa",
          a: "Posta kutun aynı kişiden saatte en fazla 6 istek alır, davet bağlantın üzerinden 32. Fazlası bir sonraki saate kadar reddedilir. Her gönderen ayrı sayılır, yani bir spamcı başkalarının sana ulaşmasını engelleyemez.",
        },
        strikes: {
          q: "İstekleri çok hızlı gönderirsen",
          a: "Hızı aşmak ya da spam kontrolünü kandırmaya çalışmak bir ceza ekler. Her ceza, o UTC gününün kalanında saatlik istek sınırını yarıya indirir, en az bire kadar; gerekenden az emek harcayan dürüst istek yalnızca düşürülür, cezalandırılmaz.",
        },
        friendCode: {
          q: "Bir arkadaş kodu çalışmıyorsa",
          a: "Kısa arkadaş kodu 24 saat geçerlidir ve her gün değişir. Kalıcı kodun ya da QR'ın, sen değiştirene kadar çalışır.",
        },
        safetyWords: {
          q: "Bir arkadaşın gerçekten o olduğundan emin olmak istersen",
          a: "Profilini aç ve Güvenlik kelimelerini doğrula'yı seç. İki satır altı kelimeyi yüz yüze ya da aramada karşılaştır. Eşleşiyorsa kimse hesap anahtarını değiştirmedi; eşleşmiyorsa o sohbete güvenme ve kodunu nasıl aldığını kontrol et.",
        },
      },
    },
    spaces: {
      title: "Space'ler",
      entries: {
        removed: {
          q: "Biri Space'ten çıkarılırsa",
          a: "Kanallarına erişimini kaybeder; oluşturduğu davetler ve katılma bağlantıları çalışmaz olur. Yeni bir davetle yeniden katılabilir.",
        },
        banned: {
          q: "Biri yasaklanırsa",
          a: "Yasağı kalkana kadar geri katılamaz; daha önce oluşturduğu davetler de çalışmaz olur.",
        },
        afterRemoval: {
          q: "Çıkarmadan hemen sonra",
          a: "Bir yönetici çevrimiçi olunca yeni mesajlar ondan kilitlenir; genelde 10 dakika içinde. O zamana kadar kanalda bir uyarı görünür.",
        },
        joinHistory: {
          q: "Bir Space'e katılırken",
          a: "Ne kadar geçmiş yükleneceğini seç: 7, 30 ya da 90 gün veya tümü. Bazı Space'ler yeni üyelere yalnızca katıldıktan sonra gönderilenleri gösterir.",
        },
        joinEdge: {
          q: "Katılmadan hemen önceki mesajları görürsen",
          a: "Cihaz saatleri biraz farklı olabilir; bu yüzden katılım, öncesindeki 5 dakikayı da içerebilir.",
        },
        roles: {
          q: "Space'te bir seçenek yoksa",
          a: "Bunu rolün belirler. Ses panelini kullanmak, sesleri yönetmek, ifadeleri yönetmek, uygulama yüklemek ve ayna olmak ayrı izinlerdir; bir yönetici verebilir.",
        },
        mirror: {
          q: "Bir Space'in aynası olursan",
          a: "Bu cihaz, Yappers açık olduğu sürece Space'in geçmişini ve dosyalarını tutar ve üyelerle paylaşır.",
        },
        leave: {
          q: "Bir Space'ten ayrılırsan",
          a: "Kanallarına erişimini kaybedersin. Yalnızca yeni bir davetle geri dönebilirsin.",
        },
        memberLimit: {
          q: "Bir Space çok kalabalıklaşırsa",
          a: "Bir Space en fazla 5.000, bir grup en fazla 1.000 üye alır. Daha büyük bir topluluk için birden fazla Space'e böl.",
        },
        joinPolicy: {
          q: "Bir Space bağlantısı seni içeri almıyorsa",
          a: "Bir Space'in katılımı davetle, her bağlantı katılımını bir üyenin onaylamasıyla ya da bağlantıya sahip herkesin katılmasıyla olabilir. Bağlantıların süresi dolabilir, kullanım sınırı olabilir ya da onay isteyebilir; bir üyeden yeni bağlantı iste.",
        },
        ownership: {
          q: "Space'in sahibi devredilirse",
          a: "Space yalnızca seçilen kişi kabul edince el değiştirir. İki kişi aynı anda kabul ederse, biri geri çekilene kadar Space'in sahibi olmaz.",
        },
        mirrorLimit: {
          q: "Bir aynanın depolama sınırını değiştirirsen",
          a: "Aynalanan bir Space varsayılan olarak 25 GB'a kadar dosya tutar; 1 GB ya da üstünü, dilersen sınırsız seçebilirsin. Bir cihaz en fazla 256 Space'i aynalar ve yalnızca Yappers açıkken.",
        },
        spaceCap: {
          q: "Space dizini sınırına ulaşırsan",
          a: "Bir hesabın Space dizini aynı anda en fazla 1.024 Space tutar. Dolu olduğunda yeni bir Space açmak ya da katılmak reddedilir; önce birinden ayrıl. Bir süredir açmadığın Space'ler arka planda uyur ve neredeyse hiç kaynak harcamaz.",
        },
      },
    },
    apps: {
      title: "Mini uygulamalar",
      entries: {
        sealed: {
          q: "Mini uygulama nelere ulaşabilir",
          a: "Mini uygulamalar internete erişimi olmayan kapalı bir görünümde çalışır. Kurtarma kelimelerini asla bunlardan birine yazma.",
        },
        appRoom: {
          q: "Uygulama odası nedir",
          a: "İçindeki herkes için tek bir mini uygulama çalıştıran bir Space kanalı. Uygulama yükleyebilen biri seçer.",
        },
        appChange: {
          q: "Odanın uygulaması değişirse",
          a: "Güncelleme herkesin verisini korur. Değiştirmek uygulamayı sıfırdan başlatır; herkesin önceden yaptıkları artık görünmez.",
        },
        ledger: {
          q: "Oda bir defterse",
          a: "Her güncelleme, kimin ne zaman gönderdiğiyle saklanır. Kimse geçmiş güncellemeleri silemez ya da uygulamayı baştan başlatamaz.",
        },
        appArriving: {
          q: "Odanın uygulaması henüz gelmediyse",
          a: "Her cihaz, uygulama dosyasının seçilenle aynı olduğunu kontrol eder; böylece herkes aynı uygulamayı çalıştırır. Dosya odayla birlikte gelir.",
        },
        live: {
          q: "Canlı oturumlar",
          a: "Canlı oturumlar özel mesajlarda ve uygulama odalarında çalışır. Aramadayken katılamazsın; dolu bir oturuma da kimse katılamaz.",
        },
        removeApp: {
          q: "Bir uygulamayı sohbetten kaldırırsan",
          a: "Uygulama ve kaydettikleri yalnızca bu cihazda silinir. Mesaj kalır, diğerleri kendi kopyasını tutar.",
        },
        lostAccess: {
          q: "Biri çıkarılır ya da bir iznini kaybederse",
          a: "Yeni güncelleme gönderemez, ama eskileri mesajlar gibi kalır. Değişiklikle kesişen bir güncelleme, onu zaten uygulamış cihazlarda kalabilir. Odayı temizlemek için uygulamasını değiştir.",
        },
        polls: {
          q: "Anket yaparsan",
          a: "Bir anketin 2 ile 10 arası seçeneği, 300 karakterlik sorusu ve 80 karakterlik seçenekleri olur. Oylar değiştirilebilir ya da geri çekilebilir; herkesin tek bir güncel oyu vardır.",
        },
        appSize: {
          q: "Bir mini uygulama çok büyükse",
          a: "Bir mini uygulama dosyası en fazla 10 MiB olabilir. Daha büyükleri eklenmeden önce reddedilir.",
        },
        asksForWords: {
          q: "Bir mini uygulama kurtarma kelimelerini isterse",
          a: "Bu bir dolandırıcılıktır. Bir mini uygulama kurtarma kelimelerini, parolanı veya kart bilgilerini asla istemez. Kapat ve gönderene bildir.",
        },
      },
    },
    media: {
      title: "Aramalar, sesler ve GIF'ler",
      entries: {
        soundboard: {
          q: "Ses paneli sınırları",
          a: "Bir Space en çok 48 ses tutar, her biri en çok 5 saniye. Bir kişinin seslerini kısabilir ya da susturabilirsin.",
        },
        windowShare: {
          q: "Paylaştığın pencere takılıyorsa",
          a: "Üstü kapalı ya da simge durumundaki bir pencere yavaş güncellenir. Görünür tut ya da tüm ekranını paylaş.",
        },
        gifs: {
          q: "GIF'ler nereden gelir",
          a: "GIF'ler doğrudan GIPHY'den yüklenir; bu yüzden GIPHY IP adresini görür. Gizli modda Yappers önce sorar, gelen GIF'ler de sen dokunana kadar yüklenmez.",
        },
        stickers: {
          q: "Çıkartmalar neden kendiliğinden yüklenir",
          a: "Çıkartmalar başka bir servisten değil, arkadaşlarından ve Space'lerinden gelir; bu yüzden kendiliğinden iner.",
        },
        callSize: {
          q: "Bir arama çok kalabalıklaşırsa",
          a: "Bir aramada en fazla 75 kişi olur. Görüntü ve ekran paylaşımı aynı aramayı kullanır.",
        },
        callRing: {
          q: "Bir arama yanıtlanmazsa",
          a: "Doğrudan bir arama 30 saniye çalar; bir cihazı arama denemesi 15 saniyede vazgeçer. Bir arama en fazla 24 saat sürebilir ve Yappers aramaları kaydetmez.",
        },
      },
    },
    files: {
      title: "Dosyalar ve fotoğraflar",
      entries: {
        receivedFile: {
          q: "Bir dosya alırsan",
          a: "Yappers türü ve tehlikeli uzantıları kontrol eder, görselleri yeniden kodlar ve arşivlerde çalışabilecek ya da dışarı çıkabilecek girdileri kontrol eder. Virüs tarayıcısı değildir; güvenmediğin dosyaları açma.",
        },
        photoMetadata: {
          q: "Bir fotoğraf gönderirsen",
          a: "Yappers fotoğraflardan konum ve diğer gizli ayrıntıları, belge, ses ve videolardan da varsayılan olarak siler. Bir biçim temizlenemiyorsa sana söyler ve gönderip göndermeyeceğine sen karar verirsin.",
        },
      },
    },
    privacy: {
      title: "Gizlilik ve hesaplar",
      entries: {
        privateMode: {
          q: "Gizli mod neyi değiştirir",
          a: "Her şey aktarma sunucularından geçer; konuştuğun kişiler ağ adresini görmez. Sunucular adresini görür ama mesajlarını asla görmez. Arama ve ekran paylaşımında kalite düşebilir; önizleme ve uyandırma bildirimi kapalı başlar.",
        },
        accounts: {
          q: "Birden fazla hesabın varsa",
          a: "Aynı anda bir hesap açıktır; diğerleri yine bildirim gönderir ve mesajları 30 güne kadar bekler. Uygulama parolası olan hesaplara yalnızca anlık bildirim gelir.",
        },
        sharing: {
          q: "Kullanmadığın hesap paylaşmaya devam ederse",
          a: "Bildirimler ve paylaşım seçiliyse Space'lerini ve dosyalarını başkaları için ulaşılabilir tutar. Pilde ya da kotalı ağda durur; Space'lerindeki kişiler bu hesapların aynı cihazda olduğunu görebilir.",
        },
        inactiveModes: {
          q: "Kullanmadığın bir hesap açık kalırsa",
          a: "Varsayılan olarak mesajlar, aramalar ve bildirimler için arka planda çalışır. Bildirimler ve paylaşım ayrıca Space'lerini ve dosyalarını sunar; Kapalı yalnızca anlık bildirimleri bırakır. Telefonda yalnızca açık hesap çalışır.",
        },
        appLock: {
          q: "Yappers'ı kilitlersen",
          a: "Uygulama parolan varsa Yappers kilitli başlar ve sen açana kadar hiçbir şey bağlanmaz. Sonradan kilitlemek eşitlemeyi, aramaları ve aktarımları sürdürür; ama bildirimler içerik göstermez.",
        },
      },
    },
    privacyServers: {
      title: "Gizlilik ve sunucular",
      entries: {
        serversSee: {
          q: "Yappers'ın sunucularının ne gördüğünü merak edersen",
          a: "Aktarma sunucuları bağlantıları, adresleri ve zamanlamayı görür; mesajları ya da dosyaları görmez. Posta kutusu boyut ve zamanlama gibi zarf ayrıntılarını görür, içeriği görmez. Bildirim servisi cihaz jetonunu ve bir mesajın mı aramanın mı beklediğini görür.",
        },
        standardPrivate: {
          q: "Standart ile Gizli modu karşılaştırırsan",
          a: "Standart doğrudan bağlantı dener; bu, ağ adresini karşı cihaza gösterir. Gizli mod herkese açık yolları atlar ve kendi Wi-Fi'nda yalnızca yerel adresleri paylaşır; dışarıdaki her şey güvendiğin aktarma sunucularından geçer.",
        },
        publicFallback: {
          q: "Aktarma sunucularımıza ulaşılamazsa",
          a: "Standart modda Yappers 45 saniye bekler, kendi sunucularını yoklar ve hiçbiri yanıt vermezse son çare olarak herkese açık aktarma sunucularını kullanır. Kendi sunucularından biri yanıt verince onları bırakır. Gizli mod bunları hiç kullanmaz.",
        },
        ownRelay: {
          q: "Kendi aktarma sunucunu çalıştırırsan",
          a: "En fazla üç kendi aktarma sunucunu ekleyebilir ve varsayılanların yerine onları kullanabilirsin. Bir Space'in önerdiği sunucu, o Space'e güvene kadar kullanılmaz.",
        },
      },
    },
    limits: {
      title: "Sınırlar",
      entries: {
        messageLength: {
          q: "Bir mesaj çok uzunsa",
          a: "Bir mesaj, altyazılar ve düzenlemeler dahil en fazla 4.000 karakter tutar. Daha uzun metin gönderilmeden reddedilir.",
        },
        fileSize: {
          q: "Bir dosya çok büyükse",
          a: "Bir dosya en fazla 64 GiB olabilir. Yappers onu 1 MiB'lik şifreli parçalara böler ve indirirken her parçayı kontrol eder.",
        },
        messageRate: {
          q: "Mesajları çok hızlı gönderirsen",
          a: "Bir Space kanalında bir kişi 5 saniyede 5 yeni mesaj gönderebilir. Yavaş mod daha katı olabilir.",
        },
      },
    },
    startup: {
      title: "Açılış ve saat",
      entries: {
        startFresh: {
          q: "Yappers verilerini okuyamazsa",
          a: "Sıfırdan başla, eski verileri kenara taşır ve asla silmez. Okunabilenleri sonra geri getirebilir, işin bitince eski klasörü silebilirsin.",
        },
        newerData: {
          q: "Verilerini daha yeni bir Yappers yazdıysa",
          a: "Açmak için uygulamayı güncelle. Bunun yerine sıfırdan başlarsan o veriler kenara taşınır.",
        },
        clock: {
          q: "Cihazının saati yanlışsa",
          a: "Saatleri 5 dakikadan fazla farklı cihazlar eşleşemez, başka adımlar da başarısız olabilir. Otomatik tarih ve saati aç.",
        },
      },
    },
  },
};
