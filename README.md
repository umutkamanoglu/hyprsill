# hyprsill

Rust ile geliştirilen, Hyprland'dan esinlenen Windows pencere yöneticisi.
Nihai hedef Explorer yerine kullanılabilen bir masaüstü kabuğu; mevcut sürüm
Explorer yanında çalışmak üzere hazırlanmış **0.3.0 geliştirme prototipidir**.

Bu sürüm ortak wallpaper teması, floating bar, launcher, hızlı kontroller,
scratchpad ve fare etkileşimleri ekler. [Yeni masaüstü deneyimi, ayar geçişi ve
deneysel önizleme](docs/DESKTOP-EXPERIENCE.md) ayrıntıları açıklar.

## Mevcut kapsam

- Dwindle ve master-stack; çalışma alanına göre yerleşim seçimi.
- Monitör başına bağımsız çalışma alanları, karma DPI ve monitör değişiklikleri.
- Odak, pencere takası, boyutlandırma, floating ve fullscreen komutları.
- Win tuşlu kısayollar; gerekli kombinasyonlarda klavye hook'u alternatifi.
- Her monitörde çalışma alanları, pencere başlığı ve saat içeren üst bar.
- DirectComposition / Direct2D / DirectWrite çizimi, kenarlıklar ve gölgeler.
- Süre ve kare hızı hedefi ayarlanabilen pencere geçişleri.
- Desteklenen sistemlerde bar arkasında blur; diğer sistemlerde düz yüzey.
- Canlı TOML yenileme, pencere kuralları ve kesintiye uğrayan oturum için kurtarma günlüğü.
- Yerel Windows ayarlar arayüzü; bütün seçenekler için formlar, kayıt listeleri,
  dosya/renk seçiciler, geçici uygulama, kaydetme ve geri alma.
- Monitör başına düz renk, resim, slayt gösterisi ve Media Foundation video arka planı.
- Ortak koyu tema; wallpaper'dan örneklenen veya elle sabitlenen renkler.
- Uygulama/açık pencere araması, ikonlar, klavye seçimi ve son kullanılanlar.
- Ses/sessiz, ağ, pil, wallpaper ve ayarlar için hızlı kontrol paneli.
- Win+fare taşıma/boyutlandırma, bırakma göstergesi, isteğe bağlı fare odağı.
- Scratchpad ve yalnızca açık CLI tercihiyle Windows Graphics Capture önizlemeleri.
- Ayrı hareket profilleri, Dwindle bölme seçenekleri ve olayla uyanan kare işçisi.

**Doğrulama durumu:** Kod derleme kontrolünden geçirildi. Kullanıcı sınırlı bir
denemede bazı kısayolların çalıştığını bildirdi. Geliştirici tarafından test,
benchmark veya uygulama çalıştırılmadı. Grafik ayarlar, resim/video arka planı,
son akıcılık/odak değişiklikleri, kurtarma ve eski Windows uyumluluğu çalışma
zamanında henüz doğrulanmadı.
Özellik listesi uygulanan kod kapsamını ifade eder.

## Platform ve derleme

Hedef Windows 10 **1507 ve sonrası**, Windows 11, x64. Geliştirme ortamı:

- Rust stable, `x86_64-pc-windows-msvc` araç zinciri.
- Visual Studio Build Tools: Desktop development with C++ ve Windows SDK.

```powershell
cargo check --workspace --locked
cargo build --release --locked
```

Çıktı: `target\release\hyprsill.exe`. Bağımlılık sürümleri `Cargo.lock` ile kilitlidir.
Derleme komutları uygulamayı başlatmaz. Otomatik test CI'ı bulunmaz.

Windows 10 1507 hedefi için yeni DPI giriş noktaları dinamik olarak aranır;
bulunmazsa eski, belgeli yöntemler kullanılır. Windows 11 backdrop özelliği
desteklenmiyorsa bar opak çizilir. Bu hedefler eski sistemde çalıştırılarak
onaylanmış bir uyumluluk sertifikası değildir.

## Kullanım

Aşağıdaki komutlar uygulamayı çalıştırır; mevcut çalışma anlaşmasına göre
kullanıcı izin verene kadar geliştirici tarafından çalıştırılmayacaktır.

```powershell
.\target\release\hyprsill.exe
.\target\release\hyprsill.exe --config C:\path\config.toml
.\target\release\hyprsill.exe --recover
.\target\release\hyprsill.exe --settings
.\target\release\hyprsill.exe --experimental-capture
```

İlk başlangıçta `%APPDATA%\hyprsill\config.toml` yoksa örnek ayarlar oluşturulur.
Dosyayı kaydetmek 200 ms beklemeyle yeniden yüklemeyi tetikler. Ayrıştırma,
doğrulama veya kısayol kurulum hatasında önceki ayarlar korunur. Eski kısayollar
geri yüklenemezse uygulama kapanıp pencereleri geri yüklemeyi dener.

Pencere kuralları pencere ilk yönetilmeye başladığında uygulanır. Mevcut
pencereler için kural değişikliklerini uygulamak yeniden başlatmayı gerektirir.
Monitör adları Windows'un `\\.\DISPLAY1` biçimindeki aygıt adlarıdır; ekran
bağlantısı değiştiğinde bu adlar da değişebilir.

Explorer kapatılmaz; registry'deki oturum kabuğu ayarı değiştirilmez.
Uygulama normal kullanıcı yetkisiyle çalışır. Yönetici olarak çalışan veya
erişilemeyen pencereler yönetilemeyebilir ve atlanır.

## Grafik ayarlar ve duvar kâğıdı

Barın üzerinde sağ tıklayın veya `hyprsill.exe --settings` kullanın. İkinci komut
çalışan örneğin ayarlarını açar; çalışan örnek yoksa Hyprsill'i başlatır. Yeni
oluşturulan ayar dosyalarında `Win+Ctrl+S` de atanır. Önceden var olan kısayollar
kendiliğinden değiştirilmez.

Sol menüde yerleşim, görünüm, hareket, bar, kısayollar, pencere kuralları,
monitör/çalışma alanları ve duvar kâğıdı sayfaları bulunur. Kısayollar ve kurallar
TOML yazmadan eklenebilir, düzenlenebilir, silinebilir ve sıralanabilir.

- **Uygula:** geçerli taslağı çalışan uygulamada dener; dosyayı değiştirmez.
- **Kaydet:** doğrular, uygular ve dosyayı atomik olarak değiştirir. Önceki içerik
  `config.toml.bak` dosyasında saklanır. Kaydetme dosyanın yorumlarını/biçimini
  yeniden düzenler; eski biçim yedekte kalır.
- **İptal:** kaydedilmemiş taslağı atar, uygulanmış ayar önizlemesini geri alır.
- **Varsayılanlar:** onay sonrasında varsayılan taslağı hazırlar; kendiliğinden kaydetmez.

Duvar kâğıdı varsayılan olarak kapalıdır. Açmak için Duvar kâğıdı sayfasından
etkinleştirin, içerik ve dosyayı seçip Uygula'ya basın. Kendi masaüstü yüzeyini
açar; Explorer açıkken masaüstü simgelerini örtebilir. Kapatıldığında yüzey
kaldırılır; Windows'un kendi arka plan ayarı değiştirilmez.

Resimlerde doldur, sığdır, uzat ve ortala seçenekleri; slayt listesinde zaman
aralığı vardır. Video döngüde oynatılır; ses, manuel duraklatma, fullscreen ve
pilde duraklatma ayarlanabilir. Windows codec desteği kullanılır; ek oynatıcı
kurulmaz. Açılamayan dosya veya eksik Media Feature Pack durumunda durum satırı /
konsola hata yazılır ve düz zemin korunur. GIF resimleri ilk kare olarak okunur;
hareketli içerik için video modu kullanılmalıdır.

Detaylar: [docs/SETTINGS.md](docs/SETTINGS.md).

## Varsayılan kısayollar

| Kısayol | İşlem |
| --- | --- |
| `Win + yön tuşu` | Yöndeki pencereye odaklan |
| `Win + Shift + yön tuşu` | Yöndeki pencereyle yer değiştir |
| `Win + Ctrl + yön tuşu` | Bölme oranını / floating boyutunu değiştir |
| `Win + 1…9` | Aktif monitörde çalışma alanı değiştir |
| `Win + Shift + 1…9` | Pencereyi çalışma alanına gönder |
| `Win + Space` | Floating aç/kapat |
| `Win + F` | Fullscreen aç/kapat |
| `Win + D` / `Win + M` | Dwindle / master-stack |
| `Win + Return` | `cmd.exe` başlat |
| `Win + Q` | Aktif pencereye normal kapatma isteği gönder |
| `Win + Ctrl + R` | Ayarları yenile |
| `Win + Ctrl + S` | Grafik ayarlar (yeni varsayılan dosyalarda) |
| `Win + Ctrl + Escape` | Hyprsill'den çık ve pencereleri geri yükle |

Kısayollar Windows'un bazı varsayılanlarını devralır. Yalnızca yapılandırılmış
kombinasyonlar yakalanır; tuş kaydı tutulmaz. `Win+L` ve `Ctrl+Alt+Del`
atanamaz. Kayıt edilemeyen kısayollar hook ile denenir; işletim sisteminin
korunan giriş davranışlarını aşma garantisi verilmez.

Tam örnek: [config/hyprsill.toml](config/hyprsill.toml).
Komutlar ve katmanlar: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Geri dönüş ve sınırlar

Pencereler değiştirilmeden önce `%LOCALAPPDATA%\hyprsill\recovery.json`
atomik olarak güncellenir. Kayıt; HWND, süreç kimliği, süreç oluşturulma zamanı,
pencere sınıfı ve pencereye eklenen bir oturum belirteciyle doğrulanır. Eski bir
HWND başka pencereye verilmişse o pencereye geri yükleme uygulanmaz.

Normal çıkışta pencere çerçeveleri ve başlangıç konumları geri yüklenir;
Hyprsill'in gizlediği pencereler görünür yapılır. Kesinti sonrasında bir sonraki
başlangıç veya `--recover`, eşleşen kayıtları geri yüklemeyi dener. Kurtarma
başarısız olursa günlük korunur. Zorla süreç sonlandırmada anlık kurtarma yapan
ayrı bir watchdog yoktur; kurtarma yeniden başlatmada yapılır. Donmuş veya
yetkisi değişmiş uygulamalarda geri yükleme garanti edilemez.

Diğer sınırlar:

- Windows sanal masaüstleriyle eşleme yoktur; Hyprsill çalışma alanları ayrıdır.
- Diğer uygulamaların içeriklerine blur uygulanmaz.
- Fullscreen ve floating davranışı uygulamanın kendi pencere yönetiminden etkilenebilir.
- Animasyon hızı bir hedeftir; Win32 zamanlayıcısı ve uygulamanın yanıtı sonucu etkiler.
- GPU aygıtı kaybında yeniden oluşturma döngüsü yerine yönetim durdurulup kurtarma denenir.
- Performans ölçümü yapılmadı; CPU, bellek veya FPS sonucu iddia edilmez.

Explorer'ın yerini alma, uygulama başlatıcı, sistem tepsisi ve kalıcı oturum
kabuğu kurulumu sonraki sürüm için ayrıca planlanacaktır.

## Lisans

MIT. Hyprland'ın kaynak kodu kopyalanmadı; proje davranışlarından esinlenildi.
Üçüncü taraf Rust bağımlılıkları kendi lisanslarına tabidir.
