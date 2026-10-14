import { safeCommandErrorCode } from "../bridge/commandErrors";
import type { Locale } from "./locale";

// One explicit IPC-code → EN/TR contract. Keep the rows together so a backend code cannot
// acquire different meanings in different features. Group only codes with the same remedy.
const rows: readonly (readonly [string, string, string])[] = [
  ["state_unavailable", "Local state is unavailable. Restart Yappers and try again.", "Yerel durum kullanılamıyor. Yappers'ı yeniden başlatıp deneyin."],
  ["platform_vault_unavailable platform_vault_access_failed app_password_keystore_unavailable app_password_keystore_failed", "Secure storage could not be opened. Unlock your system session or key store, then try again.", "Güvenli depolama açılamadı. Sistem oturumunun veya anahtar deposunun kilidini açıp yeniden deneyin."],
  ["clock_unavailable", "The device clock could not be read. Check the date and time, then try again.", "Cihaz saati okunamadı. Tarih ve saati kontrol edip yeniden deneyin."],
  ["store_io_failed", "Local data could not be opened. Check disk space and folder access, then restart Yappers.", "Yerel veriler açılamadı. Disk alanını ve klasör erişimini kontrol edip Yappers'ı yeniden başlatın."],
  ["store_corrupt", "Local data is damaged. Use account recovery to continue.", "Yerel veriler hasarlı. Devam etmek için hesap kurtarmayı kullanın."],
  ["store_schema_reset_required", "This app cannot open the saved data format. Use a compatible version or account recovery.", "Bu uygulama kayıtlı veri biçimini açamıyor. Uyumlu bir sürüm veya hesap kurtarmayı kullanın."],
  ["deadhand_wipe_unfinished", "The device wipe did not finish. Restart Yappers to retry it.", "Cihazdaki silme işlemi tamamlanmadı. Yeniden denemek için Yappers'ı yeniden başlatın."],
  ["account_exists", "This device already has an account. Open that account to continue.", "Bu cihazda zaten bir hesap var. Devam etmek için o hesabı açın."],
  ["invalid_seed_phrase recovery_words_invalid invalid_restore_words", "These recovery words are invalid. Check their order and spelling.", "Kurtarma sözcükleri geçersiz. Sıralarını ve yazımlarını kontrol edin."],
  ["seed_input_too_long", "The recovery phrase is too long. Enter only your recovery words.", "Kurtarma ifadesi çok uzun. Yalnızca kurtarma sözcüklerinizi girin."],
  ["root_seed_mismatch", "These recovery words belong to another account. Use this account's words.", "Bu kurtarma sözcükleri başka bir hesaba ait. Bu hesabın sözcüklerini kullanın."],
  ["backup_not_pending", "There is no backup to finish. Refresh the account view.", "Tamamlanacak yedek yok. Hesap görünümünü yenileyin."],
  ["backup_input_invalid backup_verification_failed", "The backup check did not match. Check the numbered words and try again.", "Yedek doğrulaması eşleşmedi. Numaralı sözcükleri kontrol edip yeniden deneyin."],
  ["app_locked", "Yappers is locked. Unlock it, then try again.", "Yappers kilitli. Kilidini açıp yeniden deneyin."],
  ["account_export_stale account_import_selection_changed", "The account or backup changed. Refresh the view and choose the backup again.", "Hesap veya yedek değişti. Görünümü yenileyip yedeği yeniden seçin."],
  ["account_export_root_unavailable device_admin_required", "This needs account-admin access. Enable it in Devices or use an admin device.", "Bu işlem hesap yöneticisi erişimi gerektiriyor. Cihazlar'dan etkinleştirin veya yönetici cihazı kullanın."],
  ["account_export_protected_path", "The backup cannot go in Yappers' data folder. Choose another folder.", "Yedek Yappers'ın veri klasörüne kaydedilemez. Başka bir klasör seçin."],
  ["account_export_too_large", "The backup exceeds the size limit. Keep your existing backup and report this problem.", "Yedek boyut sınırını aşıyor. Mevcut yedeğinizi saklayıp bu sorunu bildirin."],
  ["account_export_incomplete", "The account backup is incomplete. Keep your existing backup and retry after syncing.", "Hesap yedeği eksik. Mevcut yedeğinizi saklayıp eşitlemeden sonra yeniden deneyin."],
  ["account_import_owner_mismatch", "This backup belongs to another account. Choose this account's backup.", "Bu yedek başka bir hesaba ait. Bu hesabın yedeğini seçin."],
  ["account_import_too_large", "This backup is too large. Choose another backup file.", "Bu yedek çok büyük. Başka bir yedek dosyası seçin."],
  ["account_import_unsupported", "This backup needs a newer app. Update Yappers, then try again.", "Bu yedek daha yeni bir uygulama gerektiriyor. Yappers'ı güncelleyip yeniden deneyin."],
  ["account_import_file_changed", "The file changed while being read. Choose it again.", "Dosya okunurken değişti. Yeniden seçin."],
  ["account_import_conflict", "This backup conflicts with the saved version. Keep the current backup or choose another file.", "Bu yedek kayıtlı sürümle çakışıyor. Mevcut yedeği tutun veya başka bir dosya seçin."],
  ["account_import_invalid", "This backup could not be verified. Choose another backup file.", "Bu yedek doğrulanamadı. Başka bir yedek dosyası seçin."],
  ["account_import_nothing_pending", "There is no import to resume. Choose a backup file.", "Sürdürülecek içe aktarma yok. Bir yedek dosyası seçin."],
  ["backup_buddy_invalid", "That backup friend is invalid. Refresh your friends and choose again.", "Bu yedek arkadaşı geçersiz. Arkadaş listenizi yenileyip yeniden seçin."],
  ["backup_buddy_not_friend", "Only friends can hold your backup. Choose a friend.", "Yedeğinizi yalnızca arkadaşlar tutabilir. Bir arkadaş seçin."],
  ["invalid_pairing_code pairing_code_too_long", "That pairing code is invalid. Copy a new code from the joining device.", "Bu eşleme kodu geçersiz. Katılan cihazdan yeni bir kod kopyalayın."],
  ["pairing_device_limit", "This account has reached its device limit. Remove a device first.", "Bu hesap cihaz sınırına ulaştı. Önce bir cihaz kaldırın."],
  ["pairing_in_progress", "A device pairing is already running. Finish or cancel it first.", "Cihaz eşleme zaten sürüyor. Önce tamamlayın veya iptal edin."],
  ["pairing_not_active", "That pairing session is no longer active. Start a new one.", "Bu eşleme oturumu artık etkin değil. Yeni bir oturum başlatın."],
  ["pairing_recovery_required", "Pairing needs recovery. Resume pairing from the recovery screen.", "Eşleme kurtarma gerektiriyor. Kurtarma ekranından eşlemeyi sürdürün."],
  ["device_generation_unknown device_generation_not_active", "That device is no longer available in this view. Refresh Devices before trying again.", "Bu cihaz artık bu görünümde kullanılabilir değil. Yeniden denemeden önce Cihazlar'ı yenileyin."],
  ["cannot_revoke_local_device", "You cannot revoke the device you are using. Use another admin device.", "Kullandığınız cihazın erişimini kaldıramazsınız. Başka bir yönetici cihazı kullanın."],
  ["pairing_response_target_mismatch device_admin_response_target_mismatch device_response_target_mismatch", "The result belongs to another device. Refresh Devices and try again.", "Sonuç başka bir cihaza ait. Cihazlar'ı yenileyip yeniden deneyin."],
  ["app_password_not_set", "No app password is set. Set one in Settings first.", "Uygulama parolası ayarlanmamış. Önce Ayarlar'dan bir parola belirleyin."],
  ["app_password_current_required", "The current password is required. Enter it to continue.", "Mevcut parola gerekiyor. Devam etmek için girin."],
  ["app_password_empty", "The password is empty. Enter a password.", "Parola boş. Bir parola girin."],
  ["app_password_too_long", "The password is too long. Use at most 1,024 bytes.", "Parola çok uzun. En fazla 1.024 bayt kullanın."],
  ["app_password_wrong", "That password is wrong. Wait for the timer, then try again.", "Bu parola yanlış. Süre dolunca yeniden deneyin."],
  ["app_password_throttled", "Too many password attempts. Wait for the timer before trying again.", "Çok fazla parola denemesi yapıldı. Yeniden denemeden önce sürenin dolmasını bekleyin."],
  ["app_password_no_account", "This device has no account. Create, restore or pair an account first.", "Bu cihazda hesap yok. Önce bir hesap oluşturun, kurtarın veya eşleyin."],
  ["app_password_conflict", "The device keys changed. Refresh the view and try again.", "Cihaz anahtarları değişti. Görünümü yenileyip yeniden deneyin."],
  ["app_password_same_as_duress deadhand_duress_same_as_password", "These passwords must differ. Choose a different password.", "Bu parolalar farklı olmalı. Farklı bir parola seçin."],
  ["app_password_restore_pending", "Account recovery is still running. Wait until it finishes.", "Hesap kurtarma hâlâ sürüyor. Tamamlanmasını bekleyin."],
  ["deadhand_recovery_proof_required", "Recovery proof is missing. Confirm your saved words or another device first.", "Kurtarma kanıtı eksik. Önce sakladığınız sözcükleri veya başka bir cihazı doğrulayın."],
  ["deadhand_recovery_words_wrong", "Those words do not match. Check the numbered recovery words and try again.", "Bu sözcükler eşleşmiyor. Numaralı kurtarma sözcüklerini kontrol edip yeniden deneyin."],
  ["deadhand_recovery_words_unavailable", "This device holds no recovery words. Verify another device instead.", "Bu cihazda kurtarma sözcükleri yok. Bunun yerine başka bir cihazı doğrulayın."],
  ["deadhand_no_other_device", "There is no other device to verify. Use recovery words or pair another device first.", "Doğrulanacak başka cihaz yok. Kurtarma sözcüklerini kullanın veya önce başka bir cihaz eşleyin."],
  ["deadhand_shortcut_invalid", "That shortcut is invalid. Choose Ctrl, Alt or Win with a key.", "Bu kısayol geçersiz. Bir tuşla birlikte Ctrl, Alt veya Win seçin."],
  ["deadhand_period_invalid", "That period is invalid. Choose one of the offered periods.", "Bu süre geçersiz. Sunulan sürelerden birini seçin."],
  ["deadhand_panic_off", "The panic shortcut is off. Enable it in Settings before using it.", "Panik kısayolu kapalı. Kullanmadan önce Ayarlar'dan etkinleştirin."],
  ["deadhand_wiping", "A device wipe is running. Wait for Yappers to restart.", "Cihazdaki silme işlemi sürüyor. Yappers'ın yeniden başlamasını bekleyin."],
  ["code_malformed", "That code is invalid. Enter its 10 letters and digits, such as 4XH2K-9MQ7R.", "Bu kod geçersiz. 4XH2K-9MQ7R gibi 10 harf ve rakamını girin."],
  ["code_not_found", "No one shares this code. Check it and try again.", "Bu kodu paylaşan kimse yok. Kontrol edip yeniden deneyin."],
  ["code_expired", "This code has expired. Ask for a new one.", "Bu kodun süresi doldu. Yeni bir kod isteyin."],
  ["code_unreachable", "The code service cannot be reached. Check your connection and try again.", "Kod hizmetine ulaşılamıyor. Bağlantınızı kontrol edip yeniden deneyin."],
  ["code_wrong_kind", "This code is for a different action. Use friend codes in Add person and Space codes in Join.", "Bu kod farklı bir işlem için. Arkadaş kodlarını Kişi ekle'de, Space kodlarını Katıl'da kullanın."],
  ["own_friend_code", "That is your own code. Ask the other person for theirs.", "Bu sizin kodunuz. Diğer kişinin kodunu isteyin."],
  ["code_target_changed", "This code now leads somewhere else. Look it up again.", "Bu kod artık başka bir yere yönlendiriyor. Yeniden sorgulayın."],
  ["space_codes_full", "Too many invite codes are shared. Revoke one you no longer need.", "Çok fazla davet kodu paylaşılıyor. Artık gerek duymadığınız bir kodu iptal edin."],
  ["member_friend_code_unavailable", "They cannot receive a friend request here. Ask them to share a friend code.", "Buradan arkadaşlık isteği alamıyorlar. Arkadaş kodlarını paylaşmalarını isteyin."],
  ["friend_invite_too_long invalid_friend_invite", "That friend invite is invalid. Ask for a new invite.", "Bu arkadaş daveti geçersiz. Yeni bir davet isteyin."],
  ["friend_limit_reached", "The friend limit is 3,000. Remove a friend to add another.", "Arkadaş sınırı 3.000. Başka birini eklemek için bir arkadaş kaldırın."],
  ["friend_network_unavailable scoped_network_unavailable dm_call_network_unavailable dm_attachment_network_unavailable", "The connection is not ready. Check your connection and try again.", "Bağlantı hazır değil. Bağlantınızı kontrol edip yeniden deneyin."],
  ["friend_invite_service_unreachable", "Your personal mailbox cannot be reached. Keep Yappers open and try again.", "Kişisel posta kutunuza ulaşılamıyor. Yappers'ı açık tutup yeniden deneyin."],
  ["friend_invite_registration_rejected", "Your personal mailbox refused registration. Check its settings and try again later.", "Kişisel posta kutunuz kaydı reddetti. Ayarlarını kontrol edip daha sonra yeniden deneyin."],
  ["friend_request_retry_later", "Their request list is full. Keep Yappers open; it will retry later.", "İstek listeleri dolu. Yappers'ı açık tutun; daha sonra yeniden deneyecek."],
  ["profile_required_for_friend_request", "A profile is needed for friend requests. Set your profile first.", "Arkadaşlık istekleri için profil gerekiyor. Önce profilinizi oluşturun."],
  ["friend_request_on_probation", "New members must wait before sending friend requests here. Try again after the waiting period.", "Yeni üyeler burada arkadaşlık isteği göndermeden önce beklemeli. Bekleme süresinden sonra yeniden deneyin."],
  ["contact_not_blocked", "This person is no longer blocked. Refresh your friends list.", "Bu kişi artık engelli değil. Arkadaş listenizi yenileyin."],
  ["contact_not_friend dm_attachment_contact_unavailable invite_not_friend", "This person is not a friend. Refresh your friends list before continuing.", "Bu kişi arkadaşınız değil. Devam etmeden önce arkadaş listenizi yenileyin."],
  ["dm_call_not_a_contact", "Only friends can receive calls. Add this person as a friend first.", "Yalnızca arkadaşlar aranabilir. Önce bu kişiyi arkadaş olarak ekleyin."],
  ["invalid_display_name", "The display name is empty. Enter a name.", "Görünen ad boş. Bir ad girin."],
  ["display_name_too_long", "The display name is too long. Shorten it.", "Görünen ad çok uzun. Kısaltın."],
  ["profile_text_too_long", "The profile text is too long. Shorten it.", "Profil metni çok uzun. Kısaltın."],
  ["invalid_profile_status", "The status contains an invalid character. Remove it and try again.", "Durumda geçersiz bir karakter var. Kaldırıp yeniden deneyin."],
  ["profile_status_too_long", "The status is too long. Shorten it.", "Durum çok uzun. Kısaltın."],
  ["profile_status_uncommitted", "The custom status is not selected. Choose it or clear it before saving.", "Özel durum seçilmemiş. Kaydetmeden önce seçin veya temizleyin."],
  ["profile_refresh_pending", "Your profile was saved. Refresh the view to see it.", "Profiliniz kaydedildi. Görmek için görünümü yenileyin."],
  ["profile_avatar_empty scoped_avatar_empty", "That image is empty. Choose another image.", "Bu resim boş. Başka bir resim seçin."],
  ["profile_avatar_too_large scoped_avatar_too_large", "That image is too large. Choose a smaller image.", "Bu resim çok büyük. Daha küçük bir resim seçin."],
  ["profile_avatar_unsupported_type scoped_avatar_invalid_type", "That image type is unsupported. Choose a PNG or JPEG.", "Bu resim türü desteklenmiyor. PNG veya JPEG seçin."],
  ["profile_avatar_animated", "Animated profile photos are unsupported. Choose a still image.", "Animasyonlu profil fotoğrafları desteklenmiyor. Sabit bir resim seçin."],
  ["profile_avatar_dimensions", "The image dimensions are invalid. Resize it and try again.", "Resim boyutları geçersiz. Yeniden boyutlandırıp deneyin."],
  ["profile_avatar_malformed profile_banner_invalid", "That image could not be read. Choose another image.", "Bu resim okunamadı. Başka bir resim seçin."],
  ["packet_payload_too_large dm_attachment_text_too_long", "The message is too long. Shorten it before sending.", "Mesaj çok uzun. Göndermeden önce kısaltın."],
  ["invalid_content_type content_type_too_long", "The content type is invalid. Choose the file or message again.", "İçerik türü geçersiz. Dosyayı veya mesajı yeniden seçin."],
  ["pending_sends_full", "Too many messages are waiting. Send or discard some first.", "Çok fazla mesaj bekliyor. Önce bazılarını gönderin veya silin."],
  ["send_request_mismatch", "This pending send no longer matches the draft. Discard it and send the draft again.", "Bekleyen gönderim taslakla artık eşleşmiyor. İptal edip taslağı yeniden gönderin."],
  ["delivery_not_retryable", "This delivery cannot be retried. Refresh its status before continuing.", "Bu teslimat yeniden denenemez. Devam etmeden önce durumunu yenileyin."],
  ["direct_message_reply_outside_conversation scoped_reply_target_outside_channel", "The reply target is unavailable here. Choose another message to reply to.", "Yanıtlanacak mesaj burada kullanılamıyor. Yanıtlamak için başka bir mesaj seçin."],
  ["direct_message_change_unavailable", "This message cannot be changed. Choose one of your own available messages.", "Bu mesaj değiştirilemez. Kendi kullanılabilir mesajlarınızdan birini seçin."],
  ["direct_message_edit_empty", "A message cannot be empty. Enter text before saving.", "Mesaj boş olamaz. Kaydetmeden önce metin girin."],
  ["direct_message_reaction_unavailable", "This message is unavailable. Refresh the conversation before reacting.", "Bu mesaj kullanılamıyor. Tepki vermeden önce konuşmayı yenileyin."],
  ["direct_message_reaction_at_capacity", "This message has 20 different emoji. Remove one to add another.", "Bu mesajda 20 farklı emoji var. Başka birini eklemek için birini kaldırın."],
  ["content_resource_policy_stale", "The file policy changed. Refresh its settings before saving.", "Dosya ilkesi değişti. Kaydetmeden önce ayarlarını yenileyin."],
  ["content_resource_policy_refresh_pending", "The file policy was saved. Refresh the view to see it.", "Dosya ilkesi kaydedildi. Görmek için görünümü yenileyin."],
  ["scoped_not_member", "A required Space membership is missing. Refresh the Space before continuing.", "Gerekli Space üyeliği yok. Devam etmeden önce Space'i yenileyin."],
  ["scoped_no_channel_access", "You cannot access this channel. Ask a Space admin for access.", "Bu kanala erişemiyorsunuz. Bir Space yöneticisinden erişim isteyin."],
  ["scoped_not_found", "That Space item is unavailable. Refresh the Space and choose again.", "Bu Space öğesi kullanılamıyor. Space'i yenileyip yeniden seçin."],
  ["scoped_space_full", "This Space is full. Ask an admin to make room before joining.", "Bu Space dolu. Katılmadan önce bir yöneticiden yer açmasını isteyin."],
  ["scoped_space_limit_reached", "The Space limit is 200. Leave a Space to join another.", "Space sınırı 200. Başka birine katılmak için bir Space'ten ayrılın."],
  ["scoped_action_changed", "The Space changed during this action. Refresh it and try again.", "Bu işlem sırasında Space değişti. Yenileyip yeniden deneyin."],
  ["scoped_audio_unavailable", "Audio devices could not be listed. Connect a microphone or speaker and try again.", "Ses cihazları listelenemedi. Mikrofon veya hoparlör bağlayıp yeniden deneyin."],
  ["scoped_word_filter_blocked", "This Space's word filter blocks that message. Change the words and send it again.", "Bu Space'in kelime filtresi o mesajı engelliyor. Kelimeleri değiştirip tekrar gönder."],
  ["scoped_change_too_large", "This change affects too many members. Wait for an app update before trying it again.", "Bu değişiklik çok fazla üyeyi etkiliyor. Yeniden denemeden önce uygulama güncellemesini bekleyin."],
  ["scoped_update_required", "This Space needs a newer app. Update Yappers before managing it.", "Bu Space daha yeni bir uygulama gerektiriyor. Yönetmeden önce Yappers'ı güncelleyin."],
  ["scoped_send_paced", "Messages are being sent too fast. Wait before sending again.", "Mesajlar çok hızlı gönderiliyor. Yeniden göndermeden önce bekleyin."],
  ["scoped_newcomer_probation", "New members cannot send links, files or over 3 mentions on their first day. Remove them or wait.", "Yeni üyeler ilk gün bağlantı, dosya veya 3'ten fazla bahsetme gönderemez. Bunları kaldırın veya bekleyin."],
  ["scoped_voice_call_full", "This call has 75 people. Wait for someone to leave.", "Bu aramada 75 kişi var. Birinin ayrılmasını bekleyin."],
  ["scoped_voice_call_full_capacity", "The call's connections cannot carry more people. Try again after someone leaves.", "Aramanın bağlantıları daha fazla kişiyi taşıyamıyor. Biri ayrıldıktan sonra yeniden deneyin."],
  ["scoped_voice_call_needs_update", "Someone in this call needs a newer app. Ask them to update before joining.", "Bu aramadaki birinin uygulamayı güncellemesi gerekiyor. Katılmadan önce güncellemesini isteyin."],
  ["peer_needs_update", "The other person's app needs an update. Ask them to update Yappers.", "Diğer kişinin uygulaması güncellenmeli. Yappers'ı güncellemesini isteyin."],
  ["already_in_call call_not_ended", "Your current call is still active. End it before continuing.", "Mevcut aramanız hâlâ etkin. Devam etmeden önce sonlandırın."],
  ["dm_call_state_changed", "The call changed. Refresh its status and try again.", "Arama değişti. Durumunu yenileyip yeniden deneyin."],
  ["dm_call_unknown", "That call is no longer available. Start a new call if needed.", "Bu arama artık kullanılamıyor. Gerekiyorsa yeni bir arama başlatın."],
  ["dm_call_invalid_id", "That call reference is invalid. Refresh the call list and choose again.", "Bu arama başvurusu geçersiz. Arama listesini yenileyip yeniden seçin."],
  ["dm_call_not_in_call screen_share_not_in_call", "There is no active call. Join a call first.", "Etkin arama yok. Önce bir aramaya katılın."],
  ["dm_attachment_not_found", "This file is unavailable in the conversation. Ask the sender to share it again.", "Bu dosya konuşmada kullanılamıyor. Gönderenden yeniden paylaşmasını isteyin."],
  ["dm_attachment_not_downloaded scoped_attachment_not_downloaded", "This file is not downloaded. Download it before opening it.", "Bu dosya indirilmemiş. Açmadan önce indirin."],
  ["dm_attachment_preview_too_large scoped_attachment_preview_too_large", "This file is too large to preview. Save it and open it with another app.", "Bu dosya önizleme için çok büyük. Kaydedip başka bir uygulamayla açın."],
  ["dm_attachment_preview_unsupported scoped_attachment_preview_unsupported", "This file type cannot be previewed. Save it and open it with another app.", "Bu dosya türünün önizlemesi yapılamıyor. Kaydedip başka bir uygulamayla açın."],
  ["attachment_automatic_download_limit", "This file is too large for automatic downloads. Choose Download to get it.", "Bu dosya otomatik indirme için çok büyük. Almak için İndir'i seçin."],
  ["attachment_fetch_intent_changed attachment_save_intent_changed", "This file's details changed. Choose the file again before continuing.", "Bu dosyanın ayrıntıları değişti. Devam etmeden önce dosyayı yeniden seçin."],
  ["attachment_fetch_cancelled", "The download was cancelled. Choose Download to try again.", "İndirme iptal edildi. Yeniden denemek için İndir'i seçin."],
  ["dm_attachment_sender_unreachable", "The sender's device cannot be reached. Ask them to keep Yappers open, then retry.", "Gönderenin cihazına ulaşılamıyor. Yappers'ı açık tutmasını isteyip yeniden deneyin."],
  ["dm_attachment_sender_device_gone", "The sender's device is no longer authorized. Ask them to share the file again.", "Gönderenin cihazı artık yetkili değil. Dosyayı yeniden paylaşmasını isteyin."],
  ["dm_attachment_transfer_failed scoped_attachment_transfers_failed", "The file transfer was interrupted. Download the file again.", "Dosya aktarımı kesildi. Dosyayı yeniden indirin."],
  ["dm_attachment_corrupt", "The file could not be verified. Ask the sender to share it again.", "Dosya doğrulanamadı. Gönderenden yeniden paylaşmasını isteyin."],
  ["scoped_attachment_no_connected_peer", "Connected members cannot provide this file. Retry when a member with the file is online.", "Bağlı üyeler bu dosyayı sağlayamıyor. Dosyaya sahip bir üye çevrimiçiyken yeniden deneyin."],
  ["scoped_attachment_peers_refused", "Members refused this file request. Ask someone to share the file again.", "Üyeler bu dosya isteğini reddetti. Birinden dosyayı yeniden paylaşmasını isteyin."],
  ["space_attachment_selection_invalid space_attachment_selection_expired", "The attachment selection is no longer valid. Select the files again.", "Ek seçimi artık geçerli değil. Dosyaları yeniden seçin."],
  ["space_attachment_selection_in_use", "These attachments are being used by another send. Wait for it to finish.", "Bu ekler başka bir gönderimde kullanılıyor. Tamamlanmasını bekleyin."],
  ["space_attachment_selection_full", "The attachment limit is reached. Remove a file before adding another.", "Ek sınırına ulaşıldı. Başka birini eklemeden önce bir dosya kaldırın."],
  ["space_attachment_selection_capacity", "Too many attachment selections are open. Finish or discard one first.", "Çok fazla ek seçimi açık. Önce birini tamamlayın veya iptal edin."],
  ["space_attachment_source_unavailable", "A selected file could not be read. Check its access and select it again.", "Seçilen dosya okunamadı. Erişimini kontrol edip yeniden seçin."],
  ["space_attachment_paste_too_large", "The pasted file is too large. Choose a smaller file.", "Yapıştırılan dosya çok büyük. Daha küçük bir dosya seçin."],
  ["space_attachment_paste_invalid", "The pasted file is invalid. Select the original file instead.", "Yapıştırılan dosya geçersiz. Bunun yerine asıl dosyayı seçin."],
  ["attachment_protection_failed", "The file's safety protection failed. Try saving it again before opening it.", "Dosyanın güvenlik koruması başarısız oldu. Açmadan önce yeniden kaydetmeyi deneyin."],
  ["save_file_busy", "A file dialog is already open. Finish it before trying again.", "Bir dosya penceresi zaten açık. Yeniden denemeden önce tamamlayın."],
  ["save_file_write_failed", "The file could not be written. Choose a folder you can save to.", "Dosya yazılamadı. Kaydedebildiğiniz bir klasör seçin."],
  ["save_file_unavailable", "File saving is unavailable here. Try saving on another device.", "Burada dosya kaydetme kullanılamıyor. Başka bir cihazda kaydetmeyi deneyin."],
  ["save_logs_diagnostics_too_large", "The log report is too large to save. Copy the diagnostics instead.", "Günlük raporu kaydetmek için çok büyük. Bunun yerine tanı bilgilerini kopyalayın."],
  ["relay_urls_empty", "The relay list is empty. Add a relay URL.", "Aktarıcı listesi boş. Bir aktarıcı adresi ekleyin."],
  ["relay_urls_too_many", "There are too many relay URLs. Remove some before saving.", "Çok fazla aktarıcı adresi var. Kaydetmeden önce bazılarını kaldırın."],
  ["relay_url_invalid relay_test_invalid_url", "That relay URL is invalid. Check its address and try again.", "Bu aktarıcı adresi geçersiz. Adresi kontrol edip yeniden deneyin."],
  ["relay_url_scheme", "That relay URL uses an unsupported scheme. Use HTTPS; HTTP is allowed only for a local relay.", "Bu aktarıcı adresinin şeması desteklenmiyor. HTTPS kullanın; HTTP yalnızca yerel aktarıcı için kullanılabilir."],
  ["relay_url_too_long", "That relay URL is too long. Use a shorter URL.", "Bu aktarıcı adresi çok uzun. Daha kısa bir adres kullanın."],
  ["relay_url_duplicate", "That relay is listed twice. Remove the duplicate URL.", "Bu aktarıcı iki kez listelenmiş. Yinelenen adresi kaldırın."],
  ["mailbox_route_invalid mailbox_test_invalid_route", "That mailbox route is invalid. Check the node ID and addresses.", "Bu posta kutusu yolu geçersiz. Düğüm kimliğini ve adresleri kontrol edin."],
  ["mailbox_rotation_in_grace", "A mailbox change is still settling. Wait for the grace period to end.", "Posta kutusu değişikliği hâlâ tamamlanıyor. Geçiş süresinin bitmesini bekleyin."],
  ["mailbox_unreachable mailbox_test_unreachable account_restore_mailbox_unavailable", "The mailbox cannot be reached. Check its address and connection, then retry.", "Posta kutusuna ulaşılamıyor. Adresini ve bağlantısını kontrol edip yeniden deneyin."],
  ["mailbox_not_a_mailbox mailbox_test_not_a_mailbox", "That server is not a usable mailbox. Choose a mailbox server.", "Bu sunucu kullanılabilir bir posta kutusu değil. Bir posta kutusu sunucusu seçin."],
  ["relay_test_unreachable", "The relay did not answer. Check its address and connection, then retry.", "Aktarıcı yanıt vermedi. Adresini ve bağlantısını kontrol edip yeniden deneyin."],
  ["server_link_empty", "The server link is empty. Paste the complete link from the server owner.", "Sunucu bağlantısı boş. Sunucu sahibinden tam bağlantıyı yapıştırın."],
  ["server_link_too_long", "That server link is too long. Ask the server owner for a new link.", "Bu sunucu bağlantısı çok uzun. Sunucu sahibinden yeni bir bağlantı isteyin."],
  ["server_link_malformed", "That server link is invalid. Copy the complete link from the server owner.", "Bu sunucu bağlantısı geçersiz. Sunucu sahibinden tam bağlantıyı kopyalayın."],
  ["server_link_version", "This server link uses an unsupported version. Update Yappers or ask for a compatible link.", "Bu sunucu bağlantısının sürümü desteklenmiyor. Yappers'ı güncelleyin veya uyumlu bir bağlantı isteyin."],
  ["server_link_relays", "The server link has invalid relay addresses. Ask its owner to correct them.", "Sunucu bağlantısındaki aktarıcı adresleri geçersiz. Sahibinden düzeltmesini isteyin."],
  ["server_link_mailbox", "The server link has an invalid mailbox route. Ask its owner to correct it.", "Sunucu bağlantısındaki posta kutusu yolu geçersiz. Sahibinden düzeltmesini isteyin."],
  ["server_link_pkarr", "The server link has an invalid lookup address. Ask its owner for an HTTPS address.", "Sunucu bağlantısındaki arama adresi geçersiz. Sahibinden bir HTTPS adresi isteyin."],
  ["screen_share_not_live screen_share_not_watching", "That screen share is no longer active. Choose an active share.", "Bu ekran paylaşımı artık etkin değil. Etkin bir paylaşım seçin."],
  ["screen_share_no_speak_standing screen_share_ended_listen_standing", "Your channel access does not allow sharing. Ask an admin for speaking access.", "Kanal erişiminiz paylaşıma izin vermiyor. Bir yöneticiden konuşma erişimi isteyin."],
  ["screen_share_already_live", "You are already sharing your screen. Stop that share first.", "Ekranınızı zaten paylaşıyorsunuz. Önce bu paylaşımı durdurun."],
  ["screen_share_already_watching", "You are already watching a share. Stop watching it first.", "Zaten bir paylaşım izliyorsunuz. Önce onu izlemeyi durdurun."],
  ["screen_share_sharer_unreachable", "The sharer cannot be reached. Ask them to reconnect and try again.", "Paylaşan kişiye ulaşılamıyor. Yeniden bağlanmasını isteyip deneyin."],
  ["screen_share_blocked", "You blocked the sharer. Unblock them before watching.", "Paylaşan kişiyi engellediniz. İzlemeden önce engelini kaldırın."],
  ["screen_share_own_stream", "You cannot watch your own share here. Choose another person's share.", "Kendi paylaşımınızı burada izleyemezsiniz. Başka bir kişinin paylaşımını seçin."],
  ["screen_share_invalid_settings", "The share settings are invalid. Choose one of the offered settings.", "Paylaşım ayarları geçersiz. Sunulan ayarlardan birini seçin."],
  ["screen_share_invalid_frame", "A screen frame is invalid. Stop the share and start it again.", "Bir ekran karesi geçersiz. Paylaşımı durdurup yeniden başlatın."],
  ["screen_share_capture_cancelled", "Screen selection was cancelled. Choose a screen to share again.", "Ekran seçimi iptal edildi. Paylaşmak için yeniden bir ekran seçin."],
  ["screen_share_capture_denied", "Screen recording is not allowed. Allow it in system privacy settings and retry.", "Ekran kaydına izin verilmiyor. Sistem gizlilik ayarlarından izin verip yeniden deneyin."],
  ["screen_share_capture_unavailable", "This system cannot capture screens. Use a supported system to share.", "Bu sistem ekran yakalayamıyor. Paylaşmak için desteklenen bir sistem kullanın."],
  ["screen_share_ended_app_locked", "Screen sharing stopped when Yappers locked. Unlock it and start sharing again.", "Yappers kilitlenince ekran paylaşımı durdu. Kilidini açıp yeniden paylaşın."],
  ["screen_share_ended_source_closed", "The shared window closed. Choose another window to share.", "Paylaşılan pencere kapandı. Paylaşmak için başka bir pencere seçin."],
  ["screen_share_ended_encoder_failed", "Video encoding failed. Choose a lower quality and start sharing again.", "Video kodlama başarısız oldu. Daha düşük kalite seçip yeniden paylaşın."],
  ["screen_share_ended_capture_failed", "Screen capture stopped. Choose a screen and start sharing again.", "Ekran yakalama durdu. Bir ekran seçip yeniden paylaşın."],
  ["screen_watch_stream_ended screen_watch_not_live", "The stream ended. Choose an active share to watch.", "Yayın sona erdi. İzlemek için etkin bir paylaşım seçin."],
  ["screen_watch_full", "This stream is full. Try watching again after someone leaves.", "Bu yayın dolu. Biri ayrıldıktan sonra yeniden izlemeyi deneyin."],
  ["screen_watch_unsupported_codec", "This device cannot play the stream's video format. Use a device that supports it.", "Bu cihaz yayının video biçimini oynatamıyor. Biçimi destekleyen bir cihaz kullanın."],
  ["screen_watch_link_lost", "The connection to the stream was lost. Try watching it again.", "Yayın bağlantısı kesildi. Yeniden izlemeyi deneyin."],
  ["screen_watch_blocked", "You blocked the sharer. Unblock them before watching again.", "Paylaşan kişiyi engellediniz. Yeniden izlemeden önce engelini kaldırın."],
  ["screen_watch_decode_failed", "Video playback failed. Try watching the stream again.", "Video oynatma başarısız oldu. Yayını yeniden izlemeyi deneyin."],
  ["screen_watch_app_locked", "Watching stopped when Yappers locked. Unlock it and watch again.", "Yappers kilitlenince izleme durdu. Kilidini açıp yeniden izleyin."],
  ["link_image_invalid_url", "That media URL is invalid. Use a complete HTTP or HTTPS URL.", "Bu medya adresi geçersiz. Tam bir HTTP veya HTTPS adresi kullanın."],
  ["link_image_private_address", "That media address is private or local. Use a public URL.", "Bu medya adresi özel veya yerel. Genel bir adres kullanın."],
  ["link_image_too_many_redirects", "That media link redirects too often. Use a direct link.", "Bu medya bağlantısı çok fazla yönlendiriyor. Doğrudan bir bağlantı kullanın."],
  ["link_image_too_large", "That linked image is too large. Use a smaller image.", "Bağlantıdaki resim çok büyük. Daha küçük bir resim kullanın."],
  ["link_image_not_an_image", "That link is not a supported image. Use a PNG, JPEG, GIF or WebP link.", "Bu bağlantı desteklenen bir resim değil. PNG, JPEG, GIF veya WebP bağlantısı kullanın."],
  ["link_media_not_media", "That link is not supported audio or video. Choose another media link.", "Bu bağlantı desteklenen ses veya video değil. Başka bir medya bağlantısı seçin."],
  ["link_image_http_status", "The media server refused the request. Check the link or try again later.", "Medya sunucusu isteği reddetti. Bağlantıyı kontrol edin veya daha sonra yeniden deneyin."],
  ["update_offline", "The update service cannot be reached. Check your connection and retry.", "Güncelleme hizmetine ulaşılamıyor. Bağlantınızı kontrol edip yeniden deneyin."],
  ["update_disk", "The update could not be saved. Check disk space and folder access, then retry.", "Güncelleme kaydedilemedi. Disk alanını ve klasör erişimini kontrol edip yeniden deneyin."],
  ["update_signature", "The update could not be verified. Download it again from the trusted update service.", "Güncelleme doğrulanamadı. Güvenilir güncelleme hizmetinden yeniden indirin."],
  ["update_configuration", "The update service is not configured correctly. Contact your app provider.", "Güncelleme hizmeti doğru ayarlanmamış. Uygulamayı sağlayan kişiye başvurun."],
  ["update_changed", "The available update changed. Check for updates again.", "Kullanılabilir güncelleme değişti. Güncellemeleri yeniden kontrol edin."],
  ["update_busy", "An update is already running. Wait for it to finish.", "Bir güncelleme zaten sürüyor. Tamamlanmasını bekleyin."],
  ["update_cancelled", "The update was cancelled. Check for updates to start again.", "Güncelleme iptal edildi. Yeniden başlamak için güncellemeleri kontrol edin."],
  ["desktop_updates_unavailable", "Desktop updates are unavailable on this device. Use your platform's update method.", "Bu cihazda masaüstü güncellemeleri kullanılamıyor. Platformunuzun güncelleme yöntemini kullanın."],
  ["device_unavailable", "The microphone or speaker is unavailable. Choose another audio device.", "Mikrofon veya hoparlör kullanılamıyor. Başka bir ses cihazı seçin."],
  ["permission_denied", "Microphone access is denied. Allow it in system privacy settings and retry.", "Mikrofon erişimi reddedildi. Sistem gizlilik ayarlarından izin verip yeniden deneyin."],
  ["device_busy", "Another app is using the audio device. Close it or choose another device.", "Ses cihazını başka bir uygulama kullanıyor. Kapatın veya başka bir cihaz seçin."],
  ["unsupported", "Audio is unsupported on this device. Use a device that supports calls.", "Bu cihazda ses desteklenmiyor. Aramaları destekleyen bir cihaz kullanın."],
  ["session_busy", "Another call is using the audio. End that call before trying again.", "Sesi başka bir arama kullanıyor. Yeniden denemeden önce o aramayı sonlandırın."],
  ["media_ended", "Call audio stopped. Retry to reconnect your audio devices.", "Arama sesi durdu. Ses cihazlarını yeniden bağlamak için tekrar deneyin."],
  ["mobile_audio_route_unchanged", "The speaker change did not take effect. Check your audio devices and try again.", "Hoparlör değişikliği uygulanmadı. Ses cihazlarını kontrol edip yeniden deneyin."],
  ["qr_permission_denied", "Camera access is denied. Allow it in app settings or paste the code.", "Kamera erişimi reddedildi. Uygulama ayarlarından izin verin veya kodu yapıştırın."],
  ["qr_timeout", "The scanner timed out. Open it again or paste the code.", "Tarayıcının süresi doldu. Yeniden açın veya kodu yapıştırın."],
  ["pairing_history_unavailable", "Pairing history is unavailable. Bring an authorized device online and resume pairing.", "Eşleme geçmişi kullanılamıyor. Yetkili bir cihazı çevrimiçi yapıp eşlemeyi sürdürün."],
  ["pairing_timed_out", "The pairing code expired. Start again with a new code.", "Eşleme kodunun süresi doldu. Yeni bir kodla yeniden başlatın."],
  ["pairing_source_unavailable", "The pairing source cannot be reached. Keep an authorized device online and retry.", "Eşleme kaynağına ulaşılamıyor. Yetkili bir cihazı çevrimiçi tutup yeniden deneyin."],
  ["pairing_interrupted", "Pairing was interrupted. Resume pairing to continue.", "Eşleme kesildi. Devam etmek için eşlemeyi sürdürün."],
  ["account_restore_history_not_found", "Account history has not been found. Bring another device or a backup friend online and retry.", "Hesap geçmişi bulunamadı. Başka bir cihazı veya yedek arkadaşını çevrimiçi yapıp yeniden deneyin."],
  ["account_restore_unsupported", "This mailbox cannot restore accounts. Bring another device or a backup friend online.", "Bu posta kutusu hesap kurtaramıyor. Başka bir cihazı veya yedek arkadaşını çevrimiçi yapın."],
  ["account_restore_invalid_history", "The recovered history could not be verified. Choose another backup source and retry.", "Kurtarılan geçmiş doğrulanamadı. Başka bir yedek kaynağı seçip yeniden deneyin."],
  ["account_restore_discovery_unavailable", "Recovery sources cannot be reached. Keep your other devices or backup friends online and retry.", "Kurtarma kaynaklarına ulaşılamıyor. Diğer cihazlarınızı veya yedek arkadaşlarınızı çevrimiçi tutup yeniden deneyin."],
  ["account_restore_pending", "Account recovery is still running. Keep Yappers open.", "Hesap kurtarma hâlâ sürüyor. Yappers'ı açık tutun."],
  ["clipboard_write_failed", "The clipboard could not be written. Select the text and copy it yourself.", "Panoya yazılamadı. Metni seçip kendiniz kopyalayın."],
  ["nothing_to_cut", "There is nothing to cut. Select some text first.", "Kesilecek bir şey yok. Önce metin seçin."],
  ["invite_already_member", "They already joined this Space. Refresh the member list.", "Bu Space'e zaten katıldılar. Üye listesini yenileyin."],
  ["invite_blocked", "You blocked this person. Unblock them before inviting.", "Bu kişiyi engellediniz. Davet etmeden önce engelini kaldırın."],
  ["invite_revoked", "That invite was revoked. Create a new invite.", "Bu davet iptal edildi. Yeni bir davet oluşturun."],
];

// These backend buckets discard causes/targets or combine unrelated failures. Do not invent
// a diagnosis, permissions claim, durable outcome or remedy from their names.
export const unclassifiedCommandCodes: ReadonlySet<string> = new Set([
  "backend_unavailable", "bridge_validation_failed", "store_unavailable", "store_open_failed", "pairing_journal_failed",
  "account_initialization_failed", "account_projection_failed", "device_projection_failed", "backup_projection_failed",
  "backup_unavailable", "backup_resume_failed", "pairing_unavailable", "pairing_approval_failed", "pairing_start_failed",
  "device_admin_import_failed", "device_admin_unavailable", "device_revoke_failed", "device_unlock_failed", "friend_invite_preparation_failed",
  "friend_control_failed", "friend_decision_failed", "friend_request_setting_unavailable", "short_code_failed",
  "profile_update_failed", "profile_avatar_unavailable", "packet_network_unavailable", "packet_delivery_failed",
  "activity_projection_failed", "message_history_failed", "content_resource_policy_failed", "delivery_action_failed",
  "pending_send_storage_failed", "scoped_invalid_input", "scoped_rejected", "scoped_internal", "scoped_storage_unavailable",
  "scoped_attachment_content_unavailable", "space_authority_unavailable", "space_attachment_picker_unavailable",
  "space_attachment_staging_unavailable", "dm_attachment_invalid_input", "dm_attachment_internal", "dm_attachment_storage_unavailable",
  "dm_call_unavailable", "app_password_failed", "deadhand_failed", "mailbox_settings_unavailable", "relay_settings_unavailable",
  "presence_settings_unavailable", "screen_share_sound_unavailable", "screen_share_settings_unavailable", "screen_share_capture_failed",
  // Export's "waiting unlock" also covers a throttled/wrong root password and a failed clock read.
  "account_export_waiting_unlock", "account_export_write_failed", "account_export_authority", "account_export_unlock_unavailable", "account_export_preferences_invalid",
  "account_export_preferences_unavailable", "account_import_failed", "backup_buddy_failed", "backup_status_unavailable",
  "link_image_unavailable", "update_invalid", "update_installer", "update_install_permission", "update_internal",
  "invalid_account_id", "invalid_request_id", "invalid_delivery_id", "invalid_archive_sequence", "invalid_device_id",
  "invalid_send_request", "invalid_space_id", "invalid_space_channel_id",
  "startup_fresh_start_failed", "startup_fresh_start_unavailable", "account_start_over_failed",
  "android_native_failed", "android_native_unavailable", "android_native_timeout", "android_native_cancelled", "update_store_unavailable",
  "relay_test_unavailable", "mailbox_test_unavailable", "server_link_unavailable",
  "pairing_failed", "account_restore_activation_failed", "startup_setting_unavailable",
  "screen_watch_unavailable",
  "audio_failed",
]);

const copy = new Map<string, readonly [string, string]>();
for (const [codes, en, tr] of rows) for (const code of codes.split(" ")) {
  if (copy.has(code) || unclassifiedCommandCodes.has(code)) throw new Error(`Duplicate command error code: ${code}`);
  copy.set(code, [en, tr]);
}
export const classifiedCommandCodes: readonly string[] = [...copy.keys()];

/** Local field classifications keep the original code when the backend supplies a new one. */
export function serverLinkErrorCode(error: string): string {
  return ["empty", "too_long", "malformed", "version", "relays", "mailbox", "pkarr", "unavailable"].includes(error)
    ? "server_link_" + error : safeCommandErrorCode(error);
}

export interface CommandErrorPresentation { message: string; detailCode: string | null }

function unknownError(locale: Locale, code: string): CommandErrorPresentation {
  return {
    message: locale === "tr"
      ? "İşlem tamamlanamadı. Yeniden deneyin; sürerse ayrıntı kodunu bildirin."
      : "Could not complete this action. Try again; if it persists, report the detail code.",
    detailCode: code,
  };
}

function errorText(locale: Locale, error: CommandErrorPresentation): string {
  return error.detailCode === null ? error.message
    : `${error.message} ${locale === "tr" ? "Ayrıntı kodu" : "Detail code"}: ${error.detailCode}`;
}

/** Pure presentation: unknowns have exactly one generic message and a bounded, safe code. */
export function presentCommandError(locale: Locale, rawCode: unknown): CommandErrorPresentation {
  const code = safeCommandErrorCode(rawCode);
  const message = copy.get(code)?.[locale === "tr" ? 1 : 0];
  if (message !== undefined) return { message, detailCode: null };
  return unknownError(locale, code);
}

/** Catalog adapters include the selectable detail even in inline/field-only error surfaces. */
export function commandErrorMessage(locale: Locale, code: unknown): string {
  return errorText(locale, presentCommandError(locale, code));
}

// These successful diagnostic responses carry low-level failure families, not a diagnosis or
// recovery action. Their open string vocabulary includes bare words such as "connect" and
// "store". Keep that original safe detail code; never expose it as the message or interpret it
// as a same-named command failure. This also covers lastCatalogFailure in copied diagnostics.
export const unclassifiedDiagnosticFields = [
  "get_network_diagnostic.networkFailure",
  "get_account_sync_diagnostic.report.lastPeerGovernanceFailure",
  "get_account_sync_diagnostic.report.lastDeviceSyncFailure",
  "get_account_sync_diagnostic.report.lastCatalogFailure",
] as const;

export function diagnosticErrorMessage(locale: Locale, value: unknown): string {
  const code = typeof value === "string" && value.length <= 128 && /^[a-z][a-z0-9_]*$/.test(value)
    ? value : "backend_unavailable";
  return errorText(locale, unknownError(locale, code));
}
