# queue panel
queue-title = قائمة الانتظار
queue-history = السجل
queue-now-playing = قيد التشغيل الآن
queue-from = من
queue-from-radio = راديو { $name }
queue-next-in-queue = التالي في قائمة الانتظار
queue-up-next = التالي
queue-reset = إعادة تعيين
queue-clear = مسح
queue-added-by = أُضيفت بواسطة { $name }
queue-empty = قائمة الانتظار فارغة
queue-similar = أغانٍ مشابهة
queue-radio = تشغيل تلقائي لأغانٍ مشابهة
queue-recommended = موصى به عبر التشغيل العشوائي الذكي
queue-return-playing = العودة إلى الأغنية قيد التشغيل

# player bar
player-nothing-playing = لا يوجد شيء قيد التشغيل
player-shuffle = تشغيل عشوائي
player-shuffle-on = التشغيل العشوائي مفعّل
player-shuffle-smart = تشغيل عشوائي ذكي
player-repeat = تكرار
player-repeat-all = تكرار الكل
player-repeat-one = تكرار أغنية واحدة
player-mute = كتم الصوت
player-unmute = إلغاء كتم الصوت
player-previous = الأغنية السابقة
player-next = الأغنية التالية
player-previous-station = المحطة السابقة
player-next-station = المحطة التالية
player-fullscreen = قيد التشغيل الآن
player-fullscreen-leave = مغادرة شاشة التشغيل
player-time-left = -{ $time }
player-time-left-spoken = المتبقي { $time }
devices-this-computer = هذا الكمبيوتر
devices-connecting = جارٍ الاتصال…
devices-jam-join = الانضمام إلى Jam…
devices-jam-join-title = الانضمام إلى Jam
devices-jam-join-detail = الصق الرابط الذي شاركه معك صديقك
devices-jam-link-hint = رابط Jam
devices-jam-start = بدء Jam
devices-jam-copy = نسخ رابط Jam
devices-jam-code-menu = عرض رمز QR
devices-jam-code-title = امسح للانضمام إلى Jam الخاصة بـ { $host }
devices-jam-code-title-anonymous = امسح للانضمام إلى Jam
devices-jam-code-close = إغلاق
devices-jam-leave = مغادرة Jam
devices-jam-end = إنهاء Jam
devices-jam-host = المضيف
devices-jam-you = أنت
devices-jam-remove = إزالة
devices-jam-people = { $count ->
    [zero] لا يوجد أحد في هذه Jam
    [one] شخص واحد في هذه Jam
    [two] شخصان في هذه Jam
    [few] { $count } أشخاص في هذه Jam
    [many] { $count } شخصًا في هذه Jam
   *[other] { $count } شخص في هذه Jam
    }
devices-jam-remove-member = إزالة { $name }
devices-jam-invite-title = الانضمام إلى Jam الخاصة بـ { $host }؟
devices-jam-invite-title-anonymous = الانضمام إلى هذه Jam؟
devices-jam-invite-detail = { $count ->
    [zero] لا يوجد أحد في هذه Jam حاليًا.
    [one] يوجد شخص واحد في هذه Jam بالفعل.
    [two] يوجد شخصان في هذه Jam بالفعل.
    [few] يوجد { $count } أشخاص في هذه Jam بالفعل.
    [many] يوجد { $count } شخصًا في هذه Jam بالفعل.
   *[other] يوجد { $count } شخص في هذه Jam بالفعل.
}
devices-jam-invite-join = انضمام
player-sessions = الجلسات
devices-spotify-jams = Spotify Jams
devices-session-start = بدء جلسة
devices-session-join = الانضمام إلى جلسة…
devices-session-join-title = الانضمام إلى جلسة
devices-session-join-detail = أدخل الرمز الذي شاركه معك صديقك
devices-session-join-confirm = انضمام
player-session-looking = جارٍ البحث عن { $name } في خدمتك
player-session-held = بانتظار انتقال الجلسة من { $name }
devices-session-code = رمز الجلسة
devices-session-code-menu = عرض رمز الجلسة
devices-session-code-title = رمز الجلسة الخاص بك
devices-session-code-detail = يمكن لأي شخص مسجّل الدخول إلى { $provider } الانضمام باستخدام هذا الرمز
devices-session-code-detail-any = يمكن لأي شخص الانضمام باستخدام هذا الرمز، أيًا كانت الخدمة التي يستمع عبرها
devices-session-code-close = تم
devices-session-copy = نسخ الرمز
devices-session-leave = مغادرة الجلسة
devices-session-end = إنهاء الجلسة
devices-session-reconnecting = جارٍ إعادة الاتصال…
devices-session-people = { $count ->
    [zero] لا يوجد أحد في هذه الجلسة
    [one] شخص واحد في هذه الجلسة
    [two] شخصان في هذه الجلسة
    [few] { $count } أشخاص في هذه الجلسة
    [many] { $count } شخصًا في هذه الجلسة
   *[other] { $count } شخص في هذه الجلسة
    }
fullscreen-artwork = صورة الغلاف
fullscreen-panels = طرق عرض التشغيل

# play button
play-pause = إيقاف مؤقت
play-stop = إيقاف
play-resume = استئناف
signal-path-codec-alac = ALAC
signal-path-codec-pcm = PCM
signal-path-codec-other = برنامج ترميز آخر

# comments
comments-title = التعليقات
comments-nothing = شغّل أغنية لقراءة ما يقوله المستمعون عنها
comments-unsupported = خدمة هذه الأغنية لا تدعم التعليقات
comments-failed = تعذّر تحميل التعليقات
comments-empty = لم يعلّق أحد على هذه الأغنية بعد
comments-closed = تم إيقاف التعليقات على هذه الأغنية
comments-loading = جارٍ تحميل المزيد من التعليقات…
comments-row = { $name }: { $text }
comments-row-at = { $name } عند { $time }: { $text }
comments-play-from = تشغيل من { $time }
comments-reply = رد
comments-delete = حذف
comments-artist = فنان
comments-liked-by = أعجب بها { $name }
comments-replies = { $count ->
    [zero] لا توجد ردود
    [one] رد واحد
    [two] ردان
    [few] { $count } ردود
    [many] { $count } ردًا
   *[other] { $count } رد
}
comments-replies-hide = إخفاء الردود
comments-replies-more = المزيد من الردود
comments-read-more = قراءة المزيد
comments-loading-replies = جارٍ تحميل الردود…
comments-like = إعجاب
comments-unlike = إزالة الإعجاب
comments-likes = { $count ->
    [zero] لا توجد إعجابات
    [one] إعجاب واحد
    [two] إعجابان
    [few] { $count } إعجابات
    [many] { $count } إعجابًا
   *[other] { $count } إعجاب
}
comments-count = { $count ->
    [zero] لا توجد تعليقات
    [one] تعليق واحد
    [two] تعليقان
    [few] { $count } تعليقات
    [many] { $count } تعليقًا
   *[other] { $count } تعليق
}
comments-reposts = { $count ->
    [zero] لا توجد إعادات نشر
    [one] إعادة نشر واحدة
    [two] إعادتا نشر
    [few] { $count } إعادات نشر
    [many] { $count } إعادة نشر
   *[other] { $count } إعادة نشر
}
comments-repost = إعادة نشر
comments-unrepost = إزالة إعادة النشر
comments-count-thousands = { $value } ألف
comments-count-millions = { $value } مليون
comments-write-hint = اكتب تعليقًا
comments-reply-hint = اكتب ردًا
comments-replying = جارٍ الرد على { $name }
comments-reply-cancel = إلغاء الرد
comments-send = إرسال
comments-post-failed = تعذّر نشر التعليق
comments-age-minutes = { $count ->
    [zero] منذ أقل من دقيقة
    [one] منذ دقيقة
    [two] منذ دقيقتين
    [few] منذ { $count } دقائق
    [many] منذ { $count } دقيقة
   *[other] منذ { $count } دقيقة
}
comments-age-hours = { $count ->
    [zero] منذ أقل من ساعة
    [one] منذ ساعة
    [two] منذ ساعتين
    [few] منذ { $count } ساعات
    [many] منذ { $count } ساعة
   *[other] منذ { $count } ساعة
}
comments-age-days = { $count ->
    [zero] اليوم
    [one] منذ يوم
    [two] منذ يومين
    [few] منذ { $count } أيام
    [many] منذ { $count } يومًا
   *[other] منذ { $count } يوم
}
comments-age-weeks = { $count ->
    [zero] هذا الأسبوع
    [one] منذ أسبوع
    [two] منذ أسبوعين
    [few] منذ { $count } أسابيع
    [many] منذ { $count } أسبوعًا
   *[other] منذ { $count } أسبوع
}
comments-age-months = { $count ->
    [zero] هذا الشهر
    [one] منذ شهر
    [two] منذ شهرين
    [few] منذ { $count } أشهر
    [many] منذ { $count } شهرًا
   *[other] منذ { $count } شهر
}
comments-age-years = { $count ->
    [zero] هذا العام
    [one] منذ سنة
    [two] منذ سنتين
    [few] منذ { $count } سنوات
    [many] منذ { $count } سنة
   *[other] منذ { $count } سنة
}

# lyrics
lyrics-title = كلمات الأغنية
lyrics-idle = شغّل أغنية لعرض كلمات الأغنية
lyrics-loading = جارٍ البحث عن كلمات الأغنية…
lyrics-missing = لم يتم العثور على كلمات الأغنية، عذرًا!
lyrics-instrumental = هذه الأغنية موسيقية بدون غناء
lyrics-failed = تعذّر الوصول إلى خدمة كلمات الأغنية
lyrics-follow = متابعة الأغنية مجددًا
lyrics-copy = نسخ كلمات الأغنية
lyrics-source = كلمات الأغنية من { $source }
lyrics-source-local = كلمات الأغنية من الملف المحلي
lyrics-writers = تأليف { $writers }
lyrics-submitter = مقدّمة من { $name }
lyrics-instrumental-break = فاصل موسيقي
likers-one = أُعجب بها { $first }
likers-two = أُعجب بها { $first } و{ $second }
likers-more = أُعجب بها { $first } و{ $second } و{ $others ->
    [zero] { $others } آخرين ممن تتابعهم
    [one] شخص آخر ممن تتابعهم
    [two] شخصان آخران ممن تتابعهم
    [few] { $others } أشخاص آخرين ممن تتابعهم
    [many] { $others } شخصًا آخر ممن تتابعهم
   *[other] { $others } شخص آخر ممن تتابعهم
}

mini-player-title = المشغل المصغّر في Sonora
mini-player-new = فتح المشغل المصغّر
mini-player-main = إظهار النافذة الرئيسية

# the audio stream, as volume mixers list it
output-stream-track = Sonora · { $title } - { $artists }
output-stream-title = Sonora · { $title }
