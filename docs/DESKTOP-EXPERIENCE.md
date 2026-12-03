# 0.3 masaüstü deneyimi

Bu revizyon, Hyprland hissini yalnızca pencere döşemeye bağlamak yerine ortak
tema, floating bar, paneller ve hareket üzerinden ele alır. Explorer çalışmaya
devam eder. Sistem kabuğu veya oturum açma ayarı değiştirilmez.

## Kullanıcı yüzeyleri

- Üst bar varsayılan 40 mantıksal piksel yüksekliğinde ve ekran kenarından
  12 piksel içeridedir. Soldaki arama simgesi launcher'ı, sağ taraf hızlı
  kontrolleri açar. Çalışma alanları tıklanabilir; fare tekeri alan değiştirir.
- Launcher, Başlat menüsü kısayolları ve Windows AppsFolder kayıtlarını açık
  pencerelerle birlikte arar. Yukarı/aşağı ve Enter ile seçim, Esc ile kapatma
  desteklenir. Son açılan uygulamalar yerel olarak
  `%LOCALAPPDATA%\hyprsill\recent-apps.txt` içinde tutulur.
- Hızlı kontroller varsayılan ses aygıtının sesini/sessiz durumunu, ağ ve pil
  durumunu, wallpaper duraklatmayı ve ayarlara erişimi içerir. Wallpaper
  duraklatma oturumluk değişir; kalıcı tercihler ayarlardan kaydedilir.
- Ayarlar ortak koyu renkleri, yüzeyleri, seçim vurgularını ve yerel metin
  girişlerini kullanır. Dosya/renk seçimi ayrı STA iş parçacığındadır; ana
  pencere yönetimi bu diyalog kapanana kadar durmaz.

## Varsayılan yeni kısayollar

| Tuş | İşlem |
| --- | --- |
| `Win+R` | Uygulama/pencere araması: `launcher` |
| `Win+A` | Hızlı kontroller: `controls` |
| `Win+S` | Scratchpad göster/gizle: `toggle-special` |
| `Win+Alt+S` | Odaktaki pencereyi scratchpad'e al/önceki konumuna gönder: `send-special` |
| `Win+Ctrl+O` | Pencere seçimi: `overview` |

Bu atamalar **yeni oluşturulan** ayar dosyalarında bulunur. Var olan dosyanın
kısayolları korunur; Ayarlar → Kısayollar sayfasından yeni işlemler eklenebilir.

`Win+sol fare` pencereyi taşır. Döşeli pencere başka döşeli pencere üzerine
bırakıldığında yer değiştirir; hedef ince bir vurgu çerçevesiyle gösterilir.
Monitörler arasında bırakma desteklenir. `Win+sağ fare` boyutlandırır ve
pencereyi floating yapar. Kenar yönü başlangıç noktasına göre seçilir.
Fareyle odak varsayılan kapalıdır; açılırsa gecikme ayarlanabilir.

Scratchpad dahili alan 0'ı kullanır. Normal alan sayıları 1–32 olarak kalır.
Scratchpad oturum içinde önceki alan/floating durumunu hatırlar; kalıcı
uygulama ataması değildir. Normal çıkışta kurtarma günlüğü geçerlidir.

## Tema ve hareket

`theme.mode = "wallpaper"` seçili monitörün etkin wallpaper kaynağından küçük
bir Shell thumbnail alıp baskın rengi hesaplar. Slayt değişiminde yeniden
örneklenir; videoda kare kare renk değişmez. Thumbnail alınamazsa zemin/vurgu
rengi kullanılır. Kendi wallpaper sistemi kapalıysa Windows wallpaper yolu
kullanılır. `source_monitor` boşsa ilk monitör seçilir.

`theme.mode = "manual"` görünümdeki kişisel renkleri sabitler. Bar, paneller ve
ayarlar aynı token'ları kullanır. Blur yalnızca Hyprsill yüzeylerinde ve API
kabul edilirse uygulanır; desteklenmeyen sistemlerde opak yüzey kullanılır.

`motion` tablosunda `panel_ms`, `focus_ms`, `workspace_ms`, `window_ms`,
`reduced_motion` ve dört elemanlı `curve` bulunur. Varsayılan süreler sırasıyla
160, 100, 220 ve 180 ms'dir. Workspace süresi barın alan göstergesine uygulanır;
yerel pencerelerin görünürlüğü ve odağı gerçek Windows pencerelerinde kalır.
Tam masaüstünü kayan tek bir kompozit sahneyle değiştiren üretim yolu yoktur.

Pencere geometrisi hedeflerinden ayrı sunum geçişleri tutulur. Fare hareketleri
son hedefte birleştirilir. Kare işçisi yalnızca hareket sırasında uyanır, en
fazla bir bekleyen kare bildirimi tutar. Windows 11 compositor saati dinamik
aranır; eski sistemlerde DXGI vblank, başarısızlıkta sınırlı bekleme kullanılır.
Bar göstergesi ve panel opaklığı DirectComposition animasyonlarıdır.

Dwindle bölme eksenleri alan boyutlarına göre güncellenir. `preserve_split`
eksenleri korur; `smart_split` yeni pencereyi imlece yakın kenara göre ekler
ve bu seçimin korunmasını sağlar.

## Ayar geçişi

Şema 3 bellekte okunur. Önceki özel renkler algılanırsa manuel tema seçilir;
eski özel animasyon süresi pencere süresine taşınır. Eski dosya başlangıçta
otomatik yeniden yazılmaz. Ayarlarda Kaydet yeni alanları yazar ve önceki
baytları `config.toml.bak` olarak saklar. Kısayollar üzerine yazılmaz.

## Deneysel canlı önizleme

`hyprsill.exe --experimental-capture` ile açıkça etkinleştirilir. `overview`
en fazla altı pencerenin Windows Graphics Capture önizlemesini gösterebilir.
Taşınabilir EXE olarak çalışır; MSIX gerekmez. Windows yakalama göstergesi
kapatılmaz ve izin sınırlamaları aşılmaz. Panel kapanınca yakalama durur.

Normal modda aynı ekran yerel pencere seçimini sunar. Win10 1903 öncesi,
desteklenmeyen, kapalı veya yakalanamayan kaynaklarda gerçek pencere yönetimi
devam eder. Korumalı içerik siyah/boş kalabilir. Önizleme etkileşimli bir
uygulama kopyası değildir; seçim gerçek pencereye odaklanır.

## Doğrulama sınırı

Bu revizyonda uygulama, test veya benchmark çalıştırılmadı. Derleme başarısı;
akıcılık, görüntü, erişilebilirlik, çoklu monitör/DPI, yakalama veya Windows
1507 üzerinde çalışma onayı değildir. Kullanıcı izin verdiğinde bu yolların
çalışma zamanı doğrulaması ayrıca yapılmalıdır.

Teknik kaynaklar: [compositor saati](https://learn.microsoft.com/en-us/windows/win32/api/dcomp/nf-dcomp-dcompositionwaitforcompositorclock),
[HWND yakalama](https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createforwindow),
[Graphics Capture](https://learn.microsoft.com/en-us/windows/uwp/audio-video-camera/screen-capture).
