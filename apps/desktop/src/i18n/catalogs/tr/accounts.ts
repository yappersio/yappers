// Hesaplar (#156): kimlik şeridindeki hesap değiştirici, geçiş durumu,
// Ayarlar › Hesaplar, yeniden adlandırma ve kaldırma metinleri, sonraki
// ekranların kullandığı yönlendirilmiş bildirim ve başlangıç sözleri.

export const accountsMessages = {
  menu: {
    switch: "Hesap değiştir",
    add: "Hesap ekle",
    manage: "Hesapları yönet",
  },
  status: {
    switching: (label: string): string => `${label} hesabına geçiliyor…`,
    preparing: "Hesap hazırlanıyor…",
    busy: "O hesap hâlâ kapanıyor. Birazdan yeniden dene.",
  },
  tip: {
    oneOnline:
      "Aynı anda tek hesap çevrimiçi olur. Diğerleri mesajları biriktirir, geri döndüğünde yetişir.",
    wait: "Kullanmadığın hesabın mesajları en çok 30 gün bekler.",
  },
  confirm: {
    call: {
      title: "Geçiş yapınca arama kapanır. Devam edilsin mi?",
      body: "Araman, ses kanalın ya da ekran paylaşımın önce biter.",
      ok: "Geç",
      cancel: "Kal",
    },
    setup: {
      title: "Kurulum sürerken geçiş yapılsın mı?",
      body: "Kurulum durur, bu hesaba döndüğünde devam eder.",
    },
  },
  rename: {
    label: "Bu cihazdaki adı",
    tip: "Bu adı yalnızca sen görürsün.",
    toast: "Ad kaydedildi",
  },
  row: {
    lastUsed: (time: string): string => `Son kullanım ${time}`,
    attention: "İlgilenmen gerekiyor",
    setup: "Henüz kurulmadı",
    unnamed: "Adsız hesap",
    pushWaiting: "Yeni hareket",
  },
  remove: {
    title: (label: string): string => `${label} bu cihazdan kaldırılsın mı?`,
    body:
      "Bu cihazdaki mesajlar ve anahtarlar silinir. Geri dönmek için kurtarma kelimelerin ya da başka bir cihazın gerekir.",
    ok: "Kaldır",
    inactive: "Kaldırmak için önce bu hesaba geç.",
    offline: "Bildirimleri kapatılamadı. Yine de kaldırılsın mı?",
    toast: "Hesap kaldırıldı",
    oldData: {
      title: (label: string): string => `${label} için kenara alınan eski veriler de silinsin mi?`,
      body:
        "Baştan başla, bu hesabın önceki verilerini bu bilgisayarda kenara aldı. Hesabı kaldırmak o eski verileri ve anahtarlarını da siler; Verileri kurtar onları artık okuyamaz.",
      ok: "Eski verileri de sil",
    },
  },
  section: "Hesaplar",
  whileInactive: {
    label: "Kullanılmadığında",
    off: "Kapalı",
    offHint: "Yalnızca anlık bildirimler gelir.",
    light: "Bildirimler",
    lightHint: "Mesaj ve aramalar gelir, sana haber verir.",
    seeder: "Bildirimler ve paylaşım",
    seederHint:
      "Ayrıca Space'lerini ve dosyalarını başkalarına açık tutar. Biraz internet kullanır, pilde veya kotalı ağda durur. Durumunu paylaşıyorsan çevrimiçi görünür.",
    lockedHint: "Uygulama parolası olan hesaplara yalnızca anlık bildirim gelir.",
    unavailableHint: "Şimdilik yalnızca anlık bildirimler gelir.",
    linkHint: "Space'lerindeki kişiler bu hesapların aynı cihazda olduğunu görebilir.",
  },
  startup: {
    other: "Başka hesaba geç",
    remove: "Bu hesabı bu cihazdan kaldır",
  },
  onboarding: {
    back: (label: string): string => `${label} hesabına dön`,
  },
  picker: {
    title: "Bir hesap seç",
    lead: "Açılacak hesabı seç. Diğerlerinden de mesaj bildirimi almaya devam edersin.",
    add: "Hesap ekle",
    start: "Başlat",
    autoOpen: "Açılışta aç",
    autoOpenFor: (label: string): string => `${label} hesabını açılışta aç`,
    autoOpenHint: "Yappers açıldığında bu hesap açılır.",
    empty: "Bu cihazda henüz hesap yok.",
    unread: (count: number): string => `${count} okunmamış`,
    open: (label: string): string => `${label} hesabını başlat`,
  },
  duplicate: "Bu hesap bu cihazda zaten var.",
  notice: {
    activity: (label: string): string => `Yeni hareket · ${label}`,
    call: (label: string): string => `${label} hesabında arama`,
    other: "Başka bir hesabında yeni mesaj olabilir",
  },
  deadhandShortcut: "Bu hesap kullanımdayken çalışır.",
};
