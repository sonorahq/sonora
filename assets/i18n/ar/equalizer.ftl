equalizer-advanced = متقدم
equalizer-simple = بسيط
equalizer-sound = الصوت
equalizer-profile-default = افتراضي
equalizer-profile-new = ملف تعريف { $number }
equalizer-profile-pasted = ملف تعريف ملصق
equalizer-profile-name-hint = اسم ملف التعريف
equalizer-save-as = حفظ كملف تعريف
equalizer-rename = إعادة تسمية ملف التعريف
equalizer-delete = حذف ملف التعريف
equalizer-bass = الجهير
equalizer-treble = الحاد
equalizer-tone-reset = إعادة تعيين إلى 0 dB
equalizer-preamp = المضخم الأولي
equalizer-preamp-auto = تلقائي
equalizer-preamp-manual = يدوي
equalizer-limiter = المحدّد
equalizer-limiter-detail = يخفض القمم التي تتجاوز المستوى الكامل بدلًا من تشويهها، ليعمل التعزيز دون خفض المضخم الأولي. يعمل أثناء تفعيل معادل الصوت.
equalizer-decibels = dB
equalizer-hertz = Hz
equalizer-q = Q
equalizer-octaves = أوكتاف
equalizer-no-gain = —
equalizer-filters = الفلاتر
equalizer-no-filters = لا توجد فلاتر بعد. أضف فلترًا أو اختر إعدادًا مسبقًا أعلاه أو استورد ملف تعريف.
equalizer-add-filter = إضافة فلتر
equalizer-remove-filter = إزالة فلتر
equalizer-filter = فلتر { $number }
equalizer-filter-kind = نوع الفلتر { $number }
equalizer-kind-peak = ذروة
equalizer-kind-low-shelf = رف منخفض
equalizer-kind-high-shelf = رف مرتفع
equalizer-kind-low-pass = تمرير منخفض
equalizer-kind-high-pass = تمرير مرتفع
equalizer-kind-notch = قَطْع ضيق
equalizer-kind-band-pass = تمرير نطاق
equalizer-kind-all-pass = تمرير كلي
equalizer-transfer = استيراد وتصدير
equalizer-import = استيراد
equalizer-export = تصدير
equalizer-import-file = استيراد ملف…
equalizer-export-file = تصدير ملف…
equalizer-imported = تم استيراد { $name }
equalizer-imported-skipped = تم استيراد { $name }{ $count ->
        [zero] { "" }
        [one] ، مع تخطي سطر واحد
        [two] ، مع تخطي سطرين
        [few] ، مع تخطي { $count } أسطر
        [many] ، مع تخطي { $count } سطرًا
       *[other] ، مع تخطي { $count } سطر
    }
equalizer-import-nothing = لم يُعثر على إعدادات معادل صوت لاستيرادها
equalizer-import-too-many = لم يتم الاستيراد: { $count ->
        [zero] لا يوجد أي فلتر مفعّل
        [one] يوجد فلتر واحد مفعّل
        [two] يوجد فلتران مفعّلان
        [few] توجد { $count } فلاتر مفعّلة
        [many] يوجد { $count } فلترًا مفعّلًا
       *[other] يوجد { $count } فلتر مفعّل
    }، وهو أكثر مما يتسع له ملف التعريف
equalizer-import-too-large = لم يتم الاستيراد: النص يتجاوز 1 MB، وهو أكبر من حجم ملف تعريف معادل الصوت
equalizer-filter-limit = يتسع ملف التعريف لما يصل إلى { $max } من الفلاتر.
equalizer-paste-empty = لا تحتوي الحافظة على نص
equalizer-copied = تم نسخ ملف التعريف كنص Equalizer APO
equalizer-exported = تم تصدير ملف التعريف
equalizer-file-unreadable = تعذّرت قراءة الملف
equalizer-file-unwritable = تعذّرت كتابة الملف
equalizer-value-refused = تم الاحتفاظ بالقيمة السابقة
equalizer-skipped-line = السطر { $line }: { $reason }
equalizer-skipped-more = و{ $count ->
        [zero] لا يوجد المزيد
        [one] عنصر واحد آخر
        [two] عنصران آخران
        [few] { $count } عناصر أخرى
        [many] { $count } عنصرًا آخر
       *[other] { $count } عنصر آخر
    }
equalizer-skip-unknown-type = نوع فلتر غير معروف { $name }
equalizer-skip-unreadable = ليس فلترًا يمكن لـ Sonora قراءته
equalizer-skip-no-frequency = لا يوجد تردد
equalizer-skip-no-gain = لا يوجد كسب
equalizer-skip-no-width = لا يوجد Q أو عرض نطاق
equalizer-skip-expression = قيمة مكتوبة كمعادلة
equalizer-skip-no-preamp = المضخم الأولي ليس رقمًا
equalizer-skip-unsupported = { $name } غير مدعوم
equalizer-rules = قواعد الأجهزة
equalizer-rule-other = أي جهاز آخر
equalizer-rule-playing = قيد التشغيل الآن
equalizer-rule-replaces = يحلّ محل قاعدته
equalizer-rule-choose-device = اختر جهازًا
equalizer-mode = الوضع
equalizer-preamp-level = مستوى المضخم الأولي
equalizer-no-gain-spoken = بدون كسب
equalizer-filter-frequency = تردد الفلتر { $number }
equalizer-filter-gain = كسب الفلتر { $number }
equalizer-filter-width = عرض الفلتر { $number }
equalizer-graph = استجابة التردد
equalizer-graph-detail = { $count ->
    [0] لا توجد فلاتر
    [zero] لا توجد فلاتر
    [one] فلتر واحد
    [two] فلتران
    [few] { $count } فلاتر
    [many] { $count } فلترًا
   *[other] { $count } فلتر
    }، المضخم الأولي عند { $db } dB
equalizer-rule-device = الجهاز
equalizer-rule-choose-sound = اختر صوتًا
equalizer-rule-add = إضافة قاعدة
equalizer-rule-remove = إزالة قاعدة
equalizer-output-port = { $device } · { $port }
equalizer-invalid-frequency = يجب أن يكون التردد بين { $low } و { $high } Hz
equalizer-invalid-gain = يجب أن يكون الكسب بين { $low } و { $high } dB
equalizer-invalid-q = يجب أن تكون قيمة Q بين { $low } و { $high }
equalizer-invalid-octaves = يجب أن يكون عرض النطاق بين { $low } و { $high } أوكتاف
equalizer-invalid-shelf-octaves = يأخذ الرف قيمة Q، لا عرض النطاق
equalizer-invalid-preamp = يجب أن يكون المضخم الأولي بين { $low } و { $high } dB
equalizer-overload = تشويه بمقدار { $db } dB
equalizer-overload-slight = تشويه بأقل من 0.1 dB
equalizer-lower-preamp = خفض المضخم الأولي
equalizer-level = المستوى
equalizer-status-bit-perfect = مطابق للبتّات
equalizer-status-bit-perfect-detail = مطابق للبتّات من Sonora
equalizer-status-server = ثم يحوّله خادم الصوت إلى { $khz } kHz
equalizer-status-altered = غير مطابق للبتّات بسبب:
equalizer-status-separator = {"، "}
equalizer-status-equalized = EQ
equalizer-status-volume = مستوى الصوت
equalizer-status-normalized = موحّد المستوى
equalizer-status-direct = يُشغَّل عبر Soloist، خارج Sonora
equalizer-status-rate = { $from } → { $to } kHz
equalizer-status-bits = { $from } → { $to } bit
equalizer-status-float = Float → { $to } bit
equalizer-status-channels = { $from ->
    [1] أحادي
    [2] ستيريو
   *[other] { $from } قناة
} → { $to ->
    [1] أحادي
    [2] ستيريو
   *[other] { $to } قناة
}

# Frequency response graph
response-graph-readout = { $frequency } · { $direction ->
        [up] +{ $gain }
        [down] -{ $gain }
       *[flat] { $gain }
    } dB
