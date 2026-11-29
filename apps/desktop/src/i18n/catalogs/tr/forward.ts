/** İletme ve dosya menüleri. */
export const forwardMessages = {
  forwarded: "İletildi",

  forward: "İlet",
  forwardFile: "Dosyayı ilet",
  copyImage: "Resmi kopyala",
  imageCopied: "Resim kopyalandı",
  copyImageFailed: "Resim kopyalanamadı.",
  saveAs: "Farklı kaydet…",
  fileActions: "Dosya",

  title: "Şuraya ilet",
  search: "Sohbet ara",
  clearSearch: "Aramayı temizle",
  resultCount: (count: number): string => `${count} sohbet`,
  noMatch: (query: string): string => (query === "" ? "İletilecek sohbet henüz yok." : `"${query}" ile eşleşen sohbet yok.`),
  loading: "Sohbetler yükleniyor…",
  listLabel: "İletilecek sohbetler",
  people: "Kişiler",
  groups: "Gruplar",
  channel: (channel: string, space: string): string => `#${channel} · ${space}`,
  chosen: (count: number, limit: number): string => `${limit} sohbetten ${count} seçili`,
  limitReached: (limit: number): string => `Aynı anda en fazla ${limit} sohbete iletebilirsin.`,
  send: "İlet",
  sendTo: (count: number): string => `${count} sohbete ilet`,
  cancel: "Vazgeç",
  sending: "İletiliyor…",

  sent: (count: number): string => `${count} sohbete iletildi`,
  partlyFailed: (failed: number, total: number): string => `${total} sohbetten ${failed} tanesine iletilemedi.`,
  failed: "Mesaj iletilemedi.",

  downloadFirstTitle: "Önce dosyalar indirilsin mi?",
  downloadFirstDetail: (count: number): string =>
    count === 1
      ? "Bu mesajın bir dosyası henüz bu cihazda değil. İletme kendi kopyanı gönderir, bu yüzden önce indirilir."
      : `Bu mesajın ${count} dosyası henüz bu cihazda değil. İletme kendi kopyalarını gönderir, bu yüzden önce indirilirler.`,
  downloadFirstConfirm: "İndir",
  downloadFailed: "Bir dosya indirilemedi, bu yüzden hiçbir şey iletilmedi.",
};
