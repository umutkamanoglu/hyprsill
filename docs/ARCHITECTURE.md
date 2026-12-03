# Hyprsill mimarisi

0.3 revizyonunun tema, panel, giriş, kare saati ve isteğe bağlı yakalama
ayrıntıları [Masaüstü deneyimi](DESKTOP-EXPERIENCE.md) belgesindedir. Aşağıdaki
temel katmanlar ve kurtarma yaklaşımı korunur; eski `WM_TIMER` animasyon yolu
yerine olayla uyanan kare işçisi kullanılır.

## Katmanlar

| Crate | Sorumluluk |
| --- | --- |
| `hyprsill-core` | Geometri, pencere/monitör/çalışma alanı durumu, yerleşimler, TOML ve komutlar; Windows çağrısı içermez |
| `hyprsill-windows` | Win32 keşif ve olayları, pencere işlemleri, DPI, kısayollar, dosya bildirimi ve kurtarma |
| `hyprsill-render` | Direct3D11/DXGI aygıtı, DirectComposition yüzeyleri, Direct2D/DirectWrite çizimi, AppBar |
| `hyprsill-ui` | Yerel ayar penceresi, kategori formları, kayıt editörleri ve dosya/renk seçiciler |
| `hyprsill` | Başlangıç, olay döngüsü, politika, komut yürütme, animasyon ve katmanlar arası koordinasyon |

Win32 ve COM kaynaklarının ömrü RAII ile yönetilir. COM apartment uygulamanın
GPU kaynaklarından uzun yaşar. Hook ve dosya izleyici uygulama durumuna doğrudan
erişmez; kontrol penceresine mesaj gönderir. Durum tek ana iş parçacığında değişir.
Dosya izleyici bekleyen ayrı bir iş parçacığıdır; periyodik dizin taraması yapmaz.

## Olay ve yerleşim akışı

1. Tek örnek kilidi alınır, DPI farkındalığı kurulur, eski kurtarma kaydı işlenir.
2. Ayarlar doğrulanır; çıkış kısayolu dahil kısayollar kurulur.
3. Monitörler ve üst barlar kurulur; mevcut üst düzey pencereler keşfedilir.
4. WinEvent mesajları yönetilen pencere durumunu günceller.
5. Görünen tiled pencereler için seçili algoritma geometri hesaplar. Floating ve
   fullscreen pencereler ayrı konumlandırılır; DWM'nin görünmez çerçevesi hesaba katılır.
6. Konumlar gerçek üst pencereye göre `DeferWindowPos` gruplarıyla uygulanır.
   Toplu çağrı yalnızca belgelenmiş bayrakları kullanır; `SWP_ASYNCWINDOWPOS`
   yalnızca tekil `SetWindowPos` alternatifinde kullanılır. Toplu çağrı reddedilirse
   pencereler tek tek denenir; arada kapanan pencereler atlanır. Yaşayan bir pencere
   hâlâ konumlandırılamıyorsa HWND ve geometri içeren hata ile kurtarmaya geçilir. Animasyon
   açıksa mevcut konumdan hedefe cubic ease-out kullanılır; yeni hedef aynı
   pencerenin eski geçişinin yerini alır.
7. Geçişler bitince animasyon zamanlayıcısı durur. Saat dakikada bir yenilenir;
   boşta sürekli render veya pencere tarama döngüsü yoktur.

Animasyon zamanlayıcısı yalnızca geçişler başladığında veya ayarlanan aralık
değiştiğinde kurulur; her karede yeniden başlatılmaz. Yuvarlama nedeniyle aynı
piksel geometrisini üreten kareler yeni konumlandırma isteği göndermez. Odak
komutları yerleşimi yeniden hesaplamadan yalnızca odak/görünüm durumunu günceller.

Kuyrukta gecikmiş foreground olayları güncel Windows foreground penceresiyle
eşleşmiyorsa elenir. Başka çalışma alanındaki bir pencerenin etkinleşmesi o
çalışma alanını açarken önceliği o pencereye verir; önce hatırlanan başka bir
pencereye odaklanıp sonra geri dönmez. Görünmeyen veya minimize pencerelere
uygulama tarafından odak isteği gönderilmez.

Yerleşim ağaçları çalışma alanlarında korunur. Floating, minimize veya fullscreen
pencereler ağaçtan kalıcı silinmeden hesaplamanın dışında tutulur. Monitör
çıkarıldığında pencereler ilk kalan monitöre taşınır; floating konumları görünür
alana sığdırılır.

Pencere taşıma/boyutlandırma sırasında ilgili animasyon durur. Floating pencerenin
yeni konumu saklanır; tiled pencere işlem bitince yerleşime döner. Monitörler
arasında klavye ile taşıma, yöndeki pencereyle monitör/çalışma alanı değişimi yapar.

## Yapılandırma arayüzü

`[[bindings]]` alanları: `keys`, `command`, isteğe bağlı `argument`.

| `command` | `argument` |
| --- | --- |
| `focus`, `move`, `resize` | `"left"`, `"right"`, `"up"`, `"down"` |
| `workspace`, `send-workspace` | `1..workspace_count` arasında sayı |
| `layout` | `"dwindle"` veya `"master-stack"` |
| `launch` | Çalıştırılabilir dosya ve argümanlarının string dizisi |
| `toggle-floating`, `toggle-fullscreen`, `close`, `reload`, `settings`, `quit` | Gerekmez |

`launch` kabuk metni çalıştırmaz; dosya ve argümanlar `std::process::Command` ile
ayrı geçirilir. Çalıştırılabilir dosya PATH üzerinden veya tam yolla çözümlenir.
Uygulama başlatma hatası Hyprsill'i kapatmaz.

Pencere kurallarında `class`, `process`, `title_contains` seçicileri AND ile
birleştirilir. Sınıf ve süreç karşılaştırması büyük/küçük harfe duyarsızdır;
başlık alt metni duyarlıdır. Eşleşen kurallar sırayla uygulanır; son değer kazanır.
İşlem özellikleri `floating`, `workspace`, `monitor` alanlarıdır. Bağlı olmayan
bir monitör kuralı uygulanmaz; pencerenin mevcut monitörü korunur.

İç API'ler henüz kararlı dış API değildir. Bu sürümde IPC, eklenti ABI'ı veya
başka süreçlere açık komut sunucusu bulunmaz.

`--settings`, aynı oturumdaki mevcut kontrol penceresine yalnızca ayarları açma
mesajı gönderir; yeni bir yönetici örneği başlatmaz. Yerel ayar penceresi kendi
durumunu ana döngüde işler; pencere prosedürleri bu duruma yeniden giriş yapmaz.
Yerel modal dosya/renk seçicilerin iç mesaj döngüsünde dağıttığı kontrol olayları
korunur ve dış döngüye dönünce işlenir; timer olayları aynı kimlik için birleştirilir.
Bu modal seçimler sırasında pencere yönetimi kısa süreli bekleyebilir.

Uygulama ve kaydetme hatasında önceki yapılandırma tekrar kurulmaya çalışılır.
Geri dönüş de başarısız olursa yönetim durur ve pencere kurtarması çalışır.
Ayar penceresi açıkken harici dosya yenilemesi bekletilir; kaydetme, açılıştaki
dosya baytları değişmişse reddedilir. Karşılaştırma işbirliği yapmayan başka bir
yazıcıya karşı dosya sistemi düzeyinde tam bir kilit değildir.

Duvar kâğıdı katmanı ayrı ve kapatılabilirdir. Statik içerik WIC ile okunup GPU
yüzeyine çizilir; 64 MP sınırı ve aygıtın bitmap boyutu gözetilir. Slaytlar yalnızca
geçiş zamanı geldiğinde okunur. Video `IMFMediaEngine` ile kendi çocuk penceresine
çizilir; oynatma döngüsü Media Foundation tarafından yürütülür. `mfplat.dll`
yalnızca video gerektiğinde System32'den yüklenir; Windows N'de eksik medya
bileşenleri ana uygulamanın yüklenmesini engellemez. Codec ve medya hataları
yerel durum satırına/konsola aktarılır, sorunlu video kapatılıp düz zemin korunur.

Video sesi/duraklatma ayarları kaynak yeniden açılmadan güncellenir. Yerleşim veya
ekran alanı bildirimleri, kaynak ve monitör sınırları aynıysa videoyu yeniden
başlatmaz. Statik arka plan tek başına periyodik timer açmaz; video politikası ve
slaytlar için bir saniyelik kontrol kullanılır. HWND'ye geri dönüş yapan callback
yerine nesil kimliği taşıyan mesajlar kullanılır; eski video olayları elenir.

Wallpaper kendi üst düzey penceresidir. Explorer'ın masaüstü katmanı önünde,
normal uygulamaların altında konumlandırılır. Explorer süreçleri, registry kabuk
değeri, masaüstü simgesi dosyaları ve Windows wallpaper tercihi değiştirilmez.
Explorer katmanını bulmak için masaüstü pencere sınıflarına bakılır; bu düzenin
farklı Windows sürümlerindeki davranışı henüz çalışma zamanında doğrulanmadı.

## Görseller ve uyumluluk

DirectComposition ve Direct2D 1.1 eski hedefte de bulunan giriş noktalarıdır.
D3D11 donanım aygıtı kurulamazsa WARP denenir. Bar AppBar olarak kaydolur; Explorer
kaydı kabul etmezse alan yalnızca Hyprsill yerleşiminde ayrılır.

Süsleme pencerelerinin bölgesi uygulama içeriğini dışarıda bırakır; uygulamanın
içeriğinin üstünde giriş alan saydam bir dikdörtgen oluşturulmaz. Kenarlık/gölge
çizimleri boyut veya görünüm değişiminde yenilenir. GPU yüzeyleri ara boyutlar için
64 piksellik kapasite blokları halinde yeniden kullanılır. GPU bellek tüketimi
henüz ölçülmedi; yüzey kapasitesi pencere kapanınca serbest bırakılır.

Tek yüzeyin yeniden çizim bildirimi tüm monitörlerin çizimini geçersiz kılmaz.
Pencere bölgesi yalnızca boyut/kenar payı değişiminde yeniden kurulur; renk veya
odak değişimi bölgeyi yeniden oluşturmaz. Süsleme konumu ve Z sırası doğruysa
yeni SetWindowPos çağrısı yapılmaz. Barın göster/gizle çağrıları da görünürlük
değişimine bağlıdır. Bu azaltımların algılanan akıcılık ve performansa etkisi
çalıştırma/ölçüm yapılmadan doğrulanmış sayılmaz.

Bar blur'u yalnızca belgeli `DWMWA_SYSTEMBACKDROP_TYPE` çağrısı kabul edildiğinde
etkinleşir. Eski Windows, kapalı saydamlık, yüksek karşıtlık veya uzak oturumda
düz yüzeye dönülür. Windows 10'da belgelenmemiş accent/blur API'leri kullanılmaz.

Yeni `SetProcessDpiAwarenessContext` işlevi dinamik aranır; alternatif yol
`SetProcessDpiAwareness` kullanır. Binary importlarının kontrolü ve eski işletim
sistemlerinde fiili çalışma doğrulaması birbirinden ayrı değerlendirilmelidir.

## Hata ve kapanış

Hatalı ayarlar son geçerli yapılandırmayı değiştirmez. Windows'un odak isteğini
reddetmesi veya uygulama başlatmanın başarısız olması stderr'e yazılır. Kritik
platform/çizim hatası yönetimi durdurur ve journal üzerinden geri yüklemeyi başlatır.

Ctrl+C ve normal konsol kapatma olayları kontrol penceresine kapanış isteği gönderir.
Oturum kapanışında gizli üst düzey pencere `WM_ENDSESSION` mesajını ele alır.
İşletim sisteminin zorla sonlandırdığı veya yanıt vermeyen süreçler için sonraki
başlangıçta kurtarma gerekir. Pencere kimlikleri doğrulanmadan kayıtlar uygulanmaz.

## İzin sonrası doğrulama listesi

Bu liste uygulanmadı; kullanıcı çalıştırma izni verdiğinde kullanılacak.

- Windows 10 1507 ve Windows 11 x64'te başlatma ve düz yüzey / backdrop yolları.
- Dwindle ekleme/silme, master-stack, geçiş, floating ve fullscreen dönüşü.
- Karma DPI, negatif koordinatlar, monitör çıkarma ve başka AppBar'larla yerleşim.
- Win kısayolları, hook alternatifi, normal sistem tuşları ve çıkış kombinasyonu.
- Çalışma alanı gizleme/gösterme; minimize, diyaloglar, yönetici pencereleri.
- Hatalı TOML, atomik dosya kaydetme, kısayol geri alma ve canlı görünüm değişimi.
- Normal çıkış, Ctrl+C, kesinti sonrası `--recover`, HWND yeniden kullanımını reddetme.
- Ancak ayrıca istendiğinde CPU/RAM/GPU ölçümü ve animasyon gecikmesi benchmark'ı.
