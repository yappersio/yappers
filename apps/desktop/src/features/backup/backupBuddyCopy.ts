import { useI18n } from "../../i18n/I18nProvider";
export function useBackupBuddyCopy() {
  const { locale } = useI18n();
  return locale === "tr" ? {
    title: "Yedek arkadaşı", action: "Yedeğimi sakla", add: "Ekle", stop: "Kaldır", later: "Şimdi değil",
    benefit: "Cihazlarını kaybedersen hesabını geri almanı kolaylaştırır. Arkadaşın şifreli yedeğini saklar; içeriğini okuyamaz.",
    enable: "Arkadaş yedekleri de açılacak.", confirmTitle: "Yedek arkadaşı ekle",
    stopTitle: "Yedek arkadaşını kaldır",
    confirmDescription: (name: string) => `${name}, şifreli yedeğini saklayabilsin. İçeriğini okuyamaz.`,
    stopDescription: "Bu arkadaş artık hesabının yedeğini korumayacak.", done: "Yedek arkadaşın eklendi", stopped: "Yedek arkadaşı kaldırıldı",
    states: { none: "Henüz eklenmedi", trusted: "Onayını bekliyor", mutual: "Birbirinizi koruyorsunuz", verified: "Yedeğin doğrulandı" },
    note: "Sizi güvenilir arkadaş olarak ekledi — ", addBack: "siz de ekleyin", badge: "Yedek arkadaşı",
    protected: (n: number) => n ? `Hesabını ${n} arkadaş koruyor` : "Hesabını bir arkadaşın da korusun",
    nudge: "Yedeğin güvende olsun", nudgeAction: "Başla", choose: "Arkadaş seç", notFriend: "Önce arkadaş olun", failed: "Yedek arkadaşı güncellenemedi. Yeniden dene.",
  } : {
    title: "Backup buddy", action: "Keep my backup", add: "Add", stop: "Remove", later: "Not now",
    benefit: "Recover your account more easily if you lose your devices. Your friend keeps an encrypted backup and cannot read it.",
    enable: "Friend backups will also be enabled.", confirmTitle: "Add backup buddy",
    stopTitle: "Remove backup buddy",
    confirmDescription: (name: string) => `Let ${name} keep an encrypted backup they cannot read.`,
    stopDescription: "This friend will no longer protect a copy of your account.", done: "Backup buddy added", stopped: "Backup buddy removed",
    states: { none: "Not added yet", trusted: "Waiting for them", mutual: "You protect each other", verified: "Your backup is verified" },
    note: "Added you as a backup buddy — ", addBack: "add them too", badge: "Backup buddy",
    protected: (n: number) => n ? `Your account is protected by ${n} friends` : "Let a friend protect your account too",
    nudge: "Back up with a friend", nudgeAction: "Set up", choose: "Choose a friend", notFriend: "Become friends first", failed: "Could not update your backup buddy. Try again.",
  };
}
