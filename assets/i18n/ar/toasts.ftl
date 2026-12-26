toast-playlist-created = تم إنشاء قائمة التشغيل
toast-playlist-renamed = تمت إعادة تسمية قائمة التشغيل
toast-playlist-updated = تم تحديث قائمة التشغيل
toast-playlist-cover-changed = تم تغيير غلاف قائمة التشغيل
toast-playlist-cover-removed = تمت إزالة غلاف قائمة التشغيل
toast-playlist-reorder-unsupported = لا تتيح هذه الخدمة لـ Sonora تغيير ترتيب قائمة التشغيل
toast-playlist-reorder-ruled = تُرتَّب قائمة التشغيل هذه حسب قواعدها. غيّر الترتيب في القواعد الذكية
toast-playlist-ruled = تختار قائمة التشغيل هذه أغانيها تلقائيًا حسب قواعدها
toast-playlist-deleted = تم حذف قائمة التشغيل
toast-local-delete-failed = تعذّر حذف بعض ملفات الأغاني
toast-playlist-added = تمت إضافة قائمة التشغيل إلى مكتبتك
toast-playlist-removed = تمت إزالة قائمة التشغيل من مكتبتك
toast-playlist-visibility = تم تغيير خصوصية قائمة التشغيل
toast-folder-created = تم إنشاء المجلد
toast-folder-renamed = تمت إعادة تسمية المجلد
toast-folder-deleted = تم حذف المجلد
toast-folder-left = تم النقل خارج المجلد
toast-track-added = تمت الإضافة إلى { $name }
toast-track-removed = تمت الإزالة من { $name }
toast-track-moved = تم النقل إلى { $name }
toast-track-removed-unnamed = تمت الإزالة من قائمة التشغيل
toast-playlist-failed = تعذّر حفظ هذا التغيير
toast-playlist-busy = لا يزال تغيير آخر قيد التنفيذ
toast-playlist-load-before-removing = حمّل قائمة التشغيل بالكامل قبل إزالة الأغاني
toast-playlist-signed-out = سجّل الدخول لتعديل قوائم التشغيل
toast-guest-refused = سجّل الدخول إلى حسابك في { $name } للقيام بذلك
toast-playlist-imported = تم استيراد { $name }
toast-playlist-imported-partly = تم استيراد { $name }{ $count ->
        [zero] { "" }
        [one] ، مع استثناء أغنية واحدة غير موجودة في مكتبتك
        [two] ، مع استثناء أغنيتين غير موجودتين في مكتبتك
        [few] ، مع استثناء { $count } أغانٍ غير موجودة في مكتبتك
        [many] ، مع استثناء { $count } أغنية غير موجودة في مكتبتك
       *[other] ، مع استثناء { $count } أغنية غير موجودة في مكتبتك
    }
toast-playlist-import-empty = لا توجد أي من أغاني { $name } في مكتبتك
toast-playlist-folder-unscanned = { $name } ليس ضمن مجلدات الموسيقى لديك
toast-playlist-exported = تم تصدير قائمة التشغيل
toast-file-dialog-failed = تعذّر فتح نافذة اختيار الملفات
toast-background-image-failed = تعذّر عرض تلك الصورة كخلفية
toast-queued-track = أُضيفت { $name } إلى قائمة الانتظار
toast-next-track = ستُشغَّل { $name } تاليًا
toast-last-track = ستُشغَّل { $name } أخيرًا
toast-queued-album = أُضيف الألبوم إلى قائمة الانتظار
toast-next-album = سيُشغَّل الألبوم تاليًا
toast-last-album = سيُشغَّل الألبوم أخيرًا
toast-queued-playlist = أُضيفت قائمة التشغيل إلى قائمة الانتظار
toast-next-playlist = ستُشغَّل قائمة التشغيل تاليًا
toast-last-playlist = ستُشغَّل قائمة التشغيل أخيرًا
toast-queued-artist = أُضيف الفنان إلى قائمة الانتظار
toast-next-artist = سيُشغَّل الفنان تاليًا
toast-last-artist = سيُشغَّل الفنان أخيرًا
toast-queue-failed = تعذّرت إضافة ذلك إلى قائمة الانتظار
toast-transfer-failed = تعذّر التشغيل على ذلك الجهاز
toast-queue-local-elsewhere = لا يمكن إضافة الملفات المحلية إلى قائمة الانتظار على جهاز آخر
toast-queued-tracks = { $count ->
    [zero] لم تُضف أي أغنية إلى قائمة الانتظار
    [one] أُضيفت أغنية واحدة إلى قائمة الانتظار
    [two] أُضيفت أغنيتان إلى قائمة الانتظار
    [few] أُضيفت { $count } أغانٍ إلى قائمة الانتظار
    [many] أُضيفت { $count } أغنية إلى قائمة الانتظار
   *[other] أُضيفت { $count } أغنية إلى قائمة الانتظار
}
toast-next-tracks = { $count ->
    [zero] لن تُشغَّل أي أغنية تاليًا
    [one] ستُشغَّل أغنية واحدة تاليًا
    [two] ستُشغَّل أغنيتان تاليًا
    [few] ستُشغَّل { $count } أغانٍ تاليًا
    [many] ستُشغَّل { $count } أغنية تاليًا
   *[other] ستُشغَّل { $count } أغنية تاليًا
}
toast-last-tracks = { $count ->
    [zero] لن تُشغَّل أي أغنية أخيرًا
    [one] ستُشغَّل أغنية واحدة أخيرًا
    [two] ستُشغَّل أغنيتان أخيرًا
    [few] ستُشغَّل { $count } أغانٍ أخيرًا
    [many] ستُشغَّل { $count } أغنية أخيرًا
   *[other] ستُشغَّل { $count } أغنية أخيرًا
}
toast-queue-cleared = تم مسح قائمة الانتظار
toast-queue-removed-track = أُزيلت { $name } من قائمة الانتظار
toast-queue-removed-tracks = { $count ->
    [zero] لم تُزل أي أغنية من قائمة الانتظار
    [one] أُزيلت أغنية واحدة من قائمة الانتظار
    [two] أُزيلت أغنيتان من قائمة الانتظار
    [few] أُزيلت { $count } أغانٍ من قائمة الانتظار
    [many] أُزيلت { $count } أغنية من قائمة الانتظار
   *[other] أُزيلت { $count } أغنية من قائمة الانتظار
}
toast-sleep-ended = انتهى مؤقت النوم
toast-radio-failed = تعذّر تشغيل الراديو لـ { $name }
toast-reposted = تمت إعادة النشر لمتابعيك
toast-repost-removed = تمت إزالة إعادة النشر
toast-repost-failed = تعذّر تعديل إعادة النشر
toast-comment-delete-failed = تعذّر حذف التعليق
toast-similar-failed = تعذّر العثور على أغانٍ مشابهة لـ { $name }
toast-open-failed = تعذّر فتح { $name }
toast-open-unsupported = { $name } ليس ملف صوتي يمكن لـ Sonora تشغيله
toast-open-all-failed = { $count ->
    [zero] تعذّر فتح أي ملف
    [one] تعذّر فتح ملف واحد
    [two] تعذّر فتح ملفين
    [few] تعذّر فتح { $count } ملفات
    [many] تعذّر فتح { $count } ملفًا
   *[other] تعذّر فتح { $count } ملف
}
toast-open-some-failed = تعذّر فتح بعض الملفات
toast-keys-error = خطأ في مفتاح التشغيل
toast-keys-refused = قد لا يعمل Spotify هنا
toast-why = لماذا؟
toast-soloist-refused = لم يعد بإمكان Soloist تسجيل الدخول
toast-soloist-ready = يعمل Spotify الآن عبر Soloist
toast-soloist-remove-failed = تعذّرت إزالة Soloist
toast-sign-in-to-play = يبثّ { $name } للمستخدمين المسجّلين فقط
toast-plan-refused = لا يشغّل { $name } الموسيقى إلا ضمن خطة مدفوعة
toast-plan-upgrade = عرض الخطط
toast-restore-failed = تعذّر إعادة تسجيل الدخول إلى { $name }، فواصل Sonora العمل بدونه
toast-session-invalidated = أصبحت جلستك في { $name } غير صالحة
toast-sign-in = تسجيل الدخول
toast-track-unplayable = تعذّر تشغيل { $name }
toast-track-unavailable = { $name } غير متوفرة للبث
toast-nothing-available = لا تتوفر أي من هذه الأغاني للبث
toast-playback-stopped = توقّف التشغيل بعد تعذّر تشغيل عدة أغانٍ متتالية
toast-track-timed-out = انتهت مهلة { $name }. تحقّق من اتصالك
toast-playback-timed-out = توقّف التشغيل بعد تعذّر تشغيل عدة أغانٍ متتالية. انتهت مهلة آخر أغنية، لذا تحقّق من اتصالك
# Only SoundCloud turns Sonora down this way, and only on Windows and macOS
toast-track-unverified = لا تسمح SoundCloud لـ Sonora بتشغيل { $name } على Windows أو macOS
toast-playback-unverified = توقّف التشغيل. لا تسمح SoundCloud لـ Sonora بتشغيل هذه الأغاني على Windows أو macOS
toast-widevine-failed = فشل التشغيل
toast-widevine-borrowed = جرّب تحديث Widevine
toast-throttled = يقيّد { $name } التشغيل حاليًا. ستُعاد المحاولة بعد لحظات
toast-still-throttled = لا يزال { $name } يقيّد التشغيل. اضغط تشغيل للمحاولة مجددًا
toast-network-blocked = يرفض { $name } الاتصالات من شبكتك. إن كنت تستخدم VPN، فجرّب خادمًا آخر أو أوقفه
toast-subsonic-library-failed = تعذّر حفظ اختيار المكتبة
toast-library-add-failed = تعذّرت إضافة { $name } إلى مكتبتك
toast-library-remove-failed = تعذّرت إزالة { $name } من مكتبتك
toast-library-added = تمت الإضافة إلى مكتبتك
toast-library-removed-one = أُزيلت { $name } من مكتبتك
toast-library-songs-removed = { $count ->
        [zero] لم تُزل أي أغنية من مكتبتك
        [one] أُزيلت أغنية واحدة من مكتبتك
        [two] أُزيلت أغنيتان من مكتبتك
        [few] أُزيلت { $count } أغانٍ من مكتبتك
        [many] أُزيلت { $count } أغنية من مكتبتك
       *[other] أُزيلت { $count } أغنية من مكتبتك
    }
toast-library-albums-removed = { $count ->
        [zero] لم يُزل أي ألبوم من مكتبتك
        [one] أُزيل ألبوم واحد من مكتبتك
        [two] أُزيل ألبومان من مكتبتك
        [few] أُزيلت { $count } ألبومات من مكتبتك
        [many] أُزيل { $count } ألبومًا من مكتبتك
       *[other] أُزيل { $count } ألبوم من مكتبتك
    }
toast-playlists-removed = { $count ->
        [zero] لم تُزل أي قائمة تشغيل من مكتبتك
        [one] أُزيلت قائمة تشغيل واحدة من مكتبتك
        [two] أُزيلت قائمتا تشغيل من مكتبتك
        [few] أُزيلت { $count } قوائم تشغيل من مكتبتك
        [many] أُزيلت { $count } قائمة تشغيل من مكتبتك
       *[other] أُزيلت { $count } قائمة تشغيل من مكتبتك
    }
toast-favorite-removed = أُزيلت { $name } من مفضلتك
toast-favorite-songs-removed = { $count ->
        [zero] لم تُزل أي أغنية من مفضلتك
        [one] أُزيلت أغنية واحدة من مفضلتك
        [two] أُزيلت أغنيتان من مفضلتك
        [few] أُزيلت { $count } أغانٍ من مفضلتك
        [many] أُزيلت { $count } أغنية من مفضلتك
       *[other] أُزيلت { $count } أغنية من مفضلتك
    }
toast-favorite-albums-removed = { $count ->
        [zero] لم يُزل أي ألبوم من مفضلتك
        [one] أُزيل ألبوم واحد من مفضلتك
        [two] أُزيل ألبومان من مفضلتك
        [few] أُزيلت { $count } ألبومات من مفضلتك
        [many] أُزيل { $count } ألبومًا من مفضلتك
       *[other] أُزيل { $count } ألبوم من مفضلتك
    }
toast-favorite-artists-removed = { $count ->
        [zero] لم يُزل أي فنان من مفضلتك
        [one] أُزيل فنان واحد من مفضلتك
        [two] أُزيل فنانان من مفضلتك
        [few] أُزيل { $count } فنانين من مفضلتك
        [many] أُزيل { $count } فنانًا من مفضلتك
       *[other] أُزيل { $count } فنان من مفضلتك
    }
toast-tracks-removed = { $count ->
        [zero] لم تُزل أي أغنية من { $name }
        [one] أُزيلت أغنية واحدة من { $name }
        [two] أُزيلت أغنيتان من { $name }
        [few] أُزيلت { $count } أغانٍ من { $name }
        [many] أُزيلت { $count } أغنية من { $name }
       *[other] أُزيلت { $count } أغنية من { $name }
    }
toast-tracks-removed-unnamed = { $count ->
        [zero] لم تُزل أي أغنية من قائمة التشغيل
        [one] أُزيلت أغنية واحدة من قائمة التشغيل
        [two] أُزيلت أغنيتان من قائمة التشغيل
        [few] أُزيلت { $count } أغانٍ من قائمة التشغيل
        [many] أُزيلت { $count } أغنية من قائمة التشغيل
       *[other] أُزيلت { $count } أغنية من قائمة التشغيل
    }
toast-unpinned = تم إلغاء تثبيت { $name }
toast-tags-saved = تم حفظ وسوم { $name }
toast-tags-failed = تعذّر حفظ الوسوم
toast-output-select-failed = تعذّر تحديد { $name }
toast-output-default-failed = تعذّر تحديد جهاز النظام الافتراضي
toast-output-direct-failed = تعذّر التشغيل مباشرة على الجهاز
toast-output-rate-failed = تعذّر تغيير معدل عيّنات الجهاز
toast-library-pin-failed = تعذّر تحديث التثبيت.
toast-jam-unreadable = لا يؤدي هذا الرابط إلى جلسة Jam يمكن الانضمام إليها.
toast-jam-needs-connect = فعّل «إظهار كجهاز Spotify» في الإعدادات للانضمام إلى جلسة Jam
toast-jam-failed = تعذّر بدء جلسة Jam أو الانضمام إليها.
toast-jam-ended = انتهت جلسة Jam
toast-jam-left = غادرت جلسة Jam
toast-jam-leave-failed = تعذّر إنهاء جلسة Jam أو مغادرتها.
toast-session-needs-provider = سجّل الدخول إلى خدمة بث لبدء جلسة.
toast-session-join-needs-provider = سجّل الدخول إلى خدمة بث للانضمام إلى جلسة.
toast-session-not-found = لا توجد جلسة بهذا الرمز.
toast-session-provider = تبثّ هذه الجلسة من { $name }. سجّل الدخول إلى { $name } للانضمام إليها.
toast-session-not-here = { $name } غير متوفرة على هذه الخدمة. يتوقف التشغيل مؤقتًا حتى تنتقل الجلسة إلى الأغنية التالية.
toast-session-lookup-failed = تعذّر البحث عن { $name } على هذه الخدمة. يتوقف التشغيل مؤقتًا حتى تنتقل الجلسة إلى الأغنية التالية.
toast-session-clean-only = تتوفر نسخة منقّحة فقط من { $name } على هذه الخدمة، وهي التي تُشغَّل الآن.
toast-session-track-failed = لن تُشغَّل { $name } هنا. تبقى الجلسة عليها، ويستأنف التشغيل مع الأغنية التالية.
toast-session-unsupported = يستمع أعضاء هذه الجلسة عبر خدمات مختلفة. حدّث Sonora للانضمام إليها.
toast-session-full = تلك الجلسة ممتلئة.
toast-session-rate-limited = عدد كبير من الرموز الخاطئة. حاول مرة أخرى بعد بضع دقائق.
toast-session-too-many = تستضيف شبكتك بالفعل الحد الأقصى من الجلسات. أنهِ واحدة لبدء أخرى.
toast-session-unreachable = تعذّر الوصول إلى جلسة Sonora. حاول مرة أخرى لاحقًا.
toast-session-failed = تعذّر بدء الجلسة أو الانضمام إليها.
toast-session-lost = انقطع الاتصال بالجلسة
toast-session-ended = انتهت الجلسة
toast-session-left = غادرت الجلسة
toast-session-kicked = أزالك المضيف من الجلسة
toast-sessions-server-saved = تم حفظ خادم الجلسات
toast-sessions-server-empty = أدخل عنوان خادمك أولًا
toast-sessions-server-malformed = لا يبدو هذا كعنوان خادم صالح
toast-sessions-server-silent = لا يستجيب أي خادم جلسات Sonora على هذا العنوان، لذا لم يُحفظ
toast-cover-server-saved = تم حفظ خادم الأغلفة
toast-cover-server-empty = أدخل عنوان خادم الأغلفة أولًا

# trouble
trouble-offline = لا يوجد اتصال
trouble-offline-detail = تحقّق من اتصالك بالإنترنت وحاول مرة أخرى.
trouble-not-loaded = تعذّر التحميل
trouble-retry = إعادة المحاولة
trouble-busy = الخدمة مشغولة
trouble-busy-detail = أُرسلت طلبات كثيرة دفعة واحدة. انتظر دقيقة وحاول مرة أخرى.
trouble-blocked = هذه الشبكة محظورة
trouble-blocked-detail = ترفض الخدمة الاتصالات من شبكتك. إن كنت تستخدم VPN، فجرّب خادمًا آخر أو أوقفه.
trouble-failed-detail = حدث خطأ من جهة الخدمة. حاول مرة أخرى بعد لحظات.
toast-offline = لا يوجد اتصال. لن يُبثّ أي شيء حتى يعود الاتصال.
toast-offline-unsupported = لا تشغّل { $name } التنزيلات إلا عند الاتصال بالإنترنت.
toast-offline-mode = أنت غير متصل. اتصل بالإنترنت لبثّ هذه الأغنية.
offline-title = أنت غير متصل.
offline-go-online = الاتصال بالإنترنت
toast-download-failed = تعذّر عرض قائمة الأغاني للتنزيل.
toast-download-started = بدأ تنزيل { $name }
toast-downloads-started = { $count ->
    [zero] لم يبدأ تنزيل أي أغنية
    [one] بدأ تنزيل أغنية واحدة
    [two] بدأ تنزيل أغنيتين
    [few] بدأ تنزيل { $count } أغانٍ
    [many] بدأ تنزيل { $count } أغنية
   *[other] بدأ تنزيل { $count } أغنية
}
toast-download-cancelled = أُلغي تنزيل { $name }
toast-downloads-cancelled = { $count ->
    [zero] لم يُلغَ تنزيل أي أغنية
    [one] أُلغي تنزيل أغنية واحدة
    [two] أُلغي تنزيل أغنيتين
    [few] أُلغي تنزيل { $count } أغانٍ
    [many] أُلغي تنزيل { $count } أغنية
   *[other] أُلغي تنزيل { $count } أغنية
}
toast-settings-broken = أصلح السطر { $name } في settings.toml لحفظ التغييرات
toast-settings-unmoved = أصلح { $name } وأعد تشغيل Sonora للاحتفاظ بإعداداتك
toast-tray-unavailable = لا توجد منطقة إعلامات لوضع الأيقونة فيها
toast-autostart-failed = تعذّر تغيير تشغيل Sonora عند تسجيل الدخول
toast-link-copied = تم نسخ الرابط
toast-path-copied = تم نسخ المسار
toast-share-failed = تعذّر على الخادم إنشاء رابط مشاركة
toast-universal-link-failed = تعذّر على sono.rs العثور عليه
toast-lyrics-copied = تم نسخ كلمات الأغنية
toast-link-sign-in = سجّل الدخول إلى { $name } لفتح هذا الرابط
toast-keybind-taken = لم يعد لدى { $name } ذلك الاختصار
toast-link-unreadable = لا يؤدي هذا الرابط إلى أي محتوى يمكن لـ Sonora فتحه
toast-theme-link-unreadable = رابط السمة هذا تالف أو يحتوي على شيء آخر غير سمة
toast-theme-install-failed = تعذّر تثبيت { $name }
toast-theme-delete-failed = تعذّر حذف { $name }
toast-code-copied = تم نسخ الرمز
toast-settings-save-failed = تعذّر حفظ الإعدادات
toast-settings-overwritten = تغيّر settings.toml على القرص، لذا لم يُحفظ آخر تغيير
toast-widevine-download-failed = تعذّر تنزيل Widevine
toast-widevine-install-failed = تعذّر تثبيت Widevine
toast-widevine-remove-failed = تعذّرت إزالة Widevine
toast-library-scanned = { $count ->
    [zero] تم فحص المكتبة، ولم يُعثر على أي أغنية
    [one] تم فحص المكتبة، وعُثر على أغنية واحدة
    [two] تم فحص المكتبة، وعُثر على أغنيتين
    [few] تم فحص المكتبة، وعُثر على { $count } أغانٍ
    [many] تم فحص المكتبة، وعُثر على { $count } أغنية
   *[other] تم فحص المكتبة، وعُثر على { $count } أغنية
}
toast-scan-failed = تعذّر فحص مجلدات الموسيقى لديك
toast-scan-issues = { $count ->
    [zero] تمت قراءة جميع ملفات الموسيقى ومجلداتها
    [one] تعذّرت قراءة ملف أو مجلد موسيقى واحد
    [two] تعذّرت قراءة ملفين أو مجلدين للموسيقى
    [few] تعذّرت قراءة { $count } ملفات أو مجلدات موسيقى
    [many] تعذّرت قراءة { $count } ملفًا أو مجلدًا للموسيقى
   *[other] تعذّرت قراءة { $count } ملف أو مجلد موسيقى
}
toast-folder-removed = تمت إزالة { $name }
toast-folder-missing = لم يعد { $name } موجودًا على القرص
toast-station-not-saved = تعذّر حفظ محطة الراديو
toast-station-not-removed = تعذّرت إزالة محطة الراديو
toast-stations-imported = { $count ->
    [zero] لم تُستورد أي محطة راديو
    [one] تم استيراد محطة راديو واحدة
    [two] تم استيراد محطتي راديو
    [few] تم استيراد { $count } محطات راديو
    [many] تم استيراد { $count } محطة راديو
   *[other] تم استيراد { $count } محطة راديو
}
toast-stations-none-found = لم يُعثر على محطات راديو في هذا الملف
toast-stations-not-imported = تعذّر استيراد محطات الراديو
toast-stations-exported = تم تصدير محطات الراديو
toast-stations-not-exported = تعذّر تصدير محطات الراديو
toast-history-removed = { $count ->
    [zero] لم تُزل أي أغنية من السجل
    [one] أُزيلت من السجل
    [two] أُزيلت أغنيتان من السجل
    [few] أُزيلت { $count } أغانٍ من السجل
    [many] أُزيلت { $count } أغنية من السجل
   *[other] أُزيلت { $count } أغنية من السجل
}
toast-history-remove-failed = تعذّرت إزالة أغنية من السجل
toast-history-restore-failed = تعذّرت استعادة السجل
toast-history-clear-failed = تعذّر مسح السجل

toast-sample-plain = تم إنشاء الحدث
toast-sample-done = تم الحفظ في مكتبتك
toast-sample-info = احضر قبل 10 دقائق من الحدث.
toast-sample-warning = تنتهي جلستك خلال خمس دقائق
toast-sample-failed = تعذّر الوصول إلى الخادم
toast-sample-loading = جارٍ رفع أغانيك
toast-sample-event = تم إنشاء الحدث
toast-sample-event-detail = الأحد، 3 ديسمبر الساعة 9:00 صباحًا
toast-sample-delete = تم حذف { $name }
toast-sample-undo = تراجع
toast-sample-cancel = إلغاء
toast-sample-undone = تم التراجع
toast-sample-queued = أُضيفت { $name } إلى قائمة الانتظار
toast-sample-long = يحتوي هذا الإشعار على نص أطول بكثير من غيره، لذا يجب أن يلتف النص إلى سطر ثانٍ وربما ثالث دون إخراج زر الإغلاق من البطاقة
toast-sample-saving = جارٍ حفظ { $name }
toast-sample-saved = تم حفظ { $name }
toast-sample-save-failed = تعذّر حفظ { $name }
toast-sample-save-failed-detail = ردّ الخادم: 503 Service Unavailable
toast-sample-lasting = يبقى هذا الإشعار حتى تغلقه
toast-sample-burst = إشعار رقم { $name }
toast-scrobble-key-refused = رفض { $name } مفتاح API
toast-scrobble-key-refused-note = أعد الاتصال في الإعدادات، أو استخدم مفتاح API خاصًا بك.
