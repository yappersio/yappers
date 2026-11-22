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
          a: "Diğer cihazlarında da okundu görünür ve oradaki bildirimleri temizlenir; o sırada çevrimdışı olan cihazda bile. Bu, en son 128 kanalını kapsar; daha eskiler cihazların buluşunca eşitlenir.",
        },
        longOffline: {
          q: "Bir cihaz uzun süre çevrimdışı kaldıysa",
          a: "Geri gelince diğer cihazlarından, posta kutundan ve Space üyelerinden eşitlenir. 30 gün görülmezse etkin değil görünür, ama sen kaldırana kadar yeni mesajları okuyabilir.",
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
          a: "Güvendiğin bir arkadaşın arkadaşlarının, Space'lerinin ve ayarlarının şifreli bir kopyasını tutar, sen de onunkini. İkiniz de birbirinizin kopyasını okuyamaz, mesajlar içinde yer almaz. 14 gün kimse kopyanı doğrulamazsa Yappers sana söyler.",
        },
        restoreWords: {
          q: "Kurtarma kelimelerinle geri yüklersen",
          a: "Kelimeler hesabını geri getirir. Arkadaşlar, Space'ler ve ayarlar başka bir cihazından, güvendiğin bir arkadaşının yedeğinden ya da bir yedek dosyasından gelir.",
        },
        startEmpty: {
          q: "Boş başla'yı seçersen",
          a: "Hesaba hemen girersin. Arkadaşların eski yedeğini şimdilik saklar; bu cihazın yedekleri, onunla ne yapacağına karar verene kadar bekler.",
        },
        replaceEarlier: {
          q: "Yappers önceki yedeğini değiştirmek isterse",
          a: "Arkadaşların geri yüklemeden önceki yedeği hâlâ tutuyor. Değiştirirsen o yedek silinir ve yalnızca onda olan her şey kalıcı olarak gider; bu yüzden Yappers önce sorar.",
        },
        noBackup: {
          q: "Hiç yedek olmadan geri yüklersen",
          a: "Yappers eski cihazında son açıldığında arkadaşın olanlar, 7 gün içinde Yappers'ı açınca seni yeniden bulur: yaklaşık bir dakikada ya da uygulaması zaten açıksa en fazla 6 dakikada. Ondan sonra eklediğin bir arkadaşa yeni istek göndermen gerekebilir.",
        },
        noBackupSpaces: {
          q: "Yedek olmadan geri yüklersen Space'lerin ne olur",
          a: "Kendiliğinden geri gelirler: posta kutunda tutulan bir kayıttan, yeniden bağlandığında arkadaşlarından ya da herkese açık bir dizindeki şifreli bir kopyadan. Space hâlâ üye olduğunu doğrulayana kadar her biri olası olarak görünür.",
        },
        restoreServersDown: {
          q: "Geri yüklerken Yappers sunucuları kapalıysa",
          a: "Arkadaşların yeniden bağlandığında Space'lerini yine de geri getirebilir. Herkese açık dizindeki kopya yaklaşık 2 saat durur ve çevrimiçi bir cihazın onu tazeler. Gizli modda bu kopya yalnızca Yappers'ın kendi röleleri üzerinden gönderilir.",
        },
        fileBackup: {
          q: "Yedek dosyası kullanırsan",
          a: "Yedeği dışa aktar; arkadaşlarının, Space'lerinin, engellediklerinin ve profilinin şifreli bir kopyasını kaydeder. İçe aktarınca eksikler eklenir ve ayarlar dosyadan gelir; dosya en yeni yedeğinden eskiyse ayarların korunur.",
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
          a: "Bunu rolün belirler. Ses tahtasını kullanmak, sesleri yönetmek, ifadeleri yönetmek, uygulama yüklemek ve ayna olmak ayrı izinlerdir; bir yönetici verebilir.",
        },
        mirror: {
          q: "Bir Space'in aynası olursan",
          a: "Bu cihaz, Yappers açık olduğu sürece Space'in geçmişini ve dosyalarını tutar ve üyelerle paylaşır.",
        },
        leave: {
          q: "Bir Space'ten ayrılırsan",
          a: "Kanallarına erişimini kaybedersin. Yalnızca yeni bir davetle geri dönebilirsin.",
        },
      },
    },
    apps: {
      title: "Mini uygulamalar",
      entries: {
        sealed: {
          q: "Mini uygulama nelere ulaşabilir",
          a: "Mini uygulamalar internete erişimi olmayan kapalı bir görünümde çalışır. Kurtarma kelimelerini asla birine yazma.",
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
      },
    },
    media: {
      title: "Aramalar, sesler ve GIF'ler",
      entries: {
        soundboard: {
          q: "Ses tahtası sınırları",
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
          a: "Aynı anda bir hesap açıktır; diğerleri yine bildirim gönderir ve mesajları 30 güne kadar bekler. Uygulama şifresi olan hesaplara yalnızca anlık bildirim gelir.",
        },
        sharing: {
          q: "Kullanmadığın hesap paylaşmaya devam ederse",
          a: "Bildirimler ve paylaşım seçiliyse Space'lerini ve dosyalarını başkaları için ulaşılabilir tutar. Pilde ya da kotalı ağda durur; Space'lerindeki kişiler bu hesapların aynı cihazda olduğunu görebilir.",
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
