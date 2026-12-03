# Ayarlar ve duvar kâğıdı

0.3 tema, hareket profilleri, Dwindle/fare seçenekleri ve yeni komutlar için
[Masaüstü deneyimi](DESKTOP-EXPERIENCE.md) belgesine bakın. Eski dosyalar
bellekte uyarlanır; Kaydet önceki dosyayı yedekler. Aşağıdaki 0.2 temel ayarlar
ve wallpaper davranışları geçerliliğini korur.

0.2.0 kapsamı: Explorer yanında grafik yapılandırma ve kendi masaüstü yüzeyi.
Kalıcı kabuk kaydı, Explorer'ı kapatma, görev çubuğu/sistem tepsisi yerine geçme
ve oturum açılışına kurulum bu sürümde yapılmaz. Bu kapsam kullanıcıyla seçildi.

## Geliştirme sırası

1. Yapılandırmaya serileştirme ve wallpaper modeli ekle; eski dosyalara varsayılan ver.
2. Kaydetmeden önce doğrula; eski içerik yedeği, geçici dosya ve atomik değiştirme kullan.
3. Bütün mevcut alanlar için yerel grafik formlar ve kayıt editörleri kur.
4. Görünür geçici uygulama, kalıcı kaydetme, iptal ve hatada ayar geri dönüşünü bağla.
5. Monitör başına resim, düz renk, slayt ve yerel Media Foundation video ekle.
6. Derle; kullanıcı izin verene kadar uygulama/test/benchmark çalıştırma.
7. Kullanıcı denemesinden sonra kabuk geçişi, launcher ve tray kapsamını ayrı planla.

İlk altı adımın kodu eklendi; derleme dışındaki çalışma zamanı doğrulaması yapılmadı.

## Açma ve kaydetme

Barın üzerinde sağ tık veya:

```powershell
.\target\release\hyprsill.exe --settings
```

Yeni varsayılan dosyalarda `Win+Ctrl+S` bulunur. Eski dosyalarda Kısayollar
sayfasından `settings` işlemi eklenebilir. `--settings` çalışan uygulamanın
kullandığı dosyayı düzenler; başka `--config` profiline geçiş yapmaz.

Uygula dosyayı değiştirmez. Kaydet son geçerli ayarları diske yazar; her kaydetmede
bir önceki içerik `.toml.bak` olarak tutulur. İptal geçici olarak uygulanan
yapılandırmayı açılıştaki / son kaydedilen ayarlara döndürür. Bu, açılıp kapanmış
uygulamaları veya kullanıcının arada yaptığı pencere işlemlerini geri alan bir
oturum anlık görüntüsü değildir.

Dosya dışarıdan düzenlendiyse üzerine yazılmaz. Pencereyi kapatıp tekrar açın;
geçerli harici değişiklikler pencere kapatılınca yüklenir. Sayı, renk, workspace,
tuş kombinasyonu ve zorunlu çıkış kısayolu doğrulanır. Hatalı taslak dosyaya yazılmaz.

## Sayfalar

| Sayfa | Kontroller |
| --- | --- |
| Yerleşim | Dwindle/master-stack, 1–32 çalışma alanı, iç/dış boşluk |
| Görünüm | Aktif/pasif kenarlık, bar/yazı rengi, kenarlık, gölge, blur |
| Hareket | Etkinlik, 0–2000 ms süre, 15–240 FPS hedefi |
| Üst bar | Görünürlük, yükseklik, font, yazı boyutu |
| Kısayollar | Tuş, işlem ve argüman; ekle/düzenle/sil/sırala |
| Pencere kuralları | Sınıf, süreç ve başlık seçicileri; floating, alan, monitör |
| Monitörler ve alanlar | Monitör aygıtı + alan numarası için yerleşim |
| Duvar kâğıdı | Varsayılan içerik, dosya/liste, yerleşim, zemin, süre, video kontrolleri |
| Monitör arka planları | Her monitöre ayrı içerik/dosya/liste/yerleşim/renk |

Kural seçicileri AND ile eşleşir, son eşleşen değer kazanır. Sıralama bu yüzden
anlamlıdır. Kurallar pencere yönetilmeye başladığında uygulanır; mevcut pencereler
için bu sürümde yeniden başlatma gerekir. Monitör listesi bağlı aygıt adlarını
gösterir; ekran takılı değilken gelecekte kullanılacak ad elle yazılabilir.

Kısayol argümanları:

- `focus`, `move`, `resize`: `left`, `right`, `up`, `down`.
- `workspace`, `send-workspace`: çalışma alanı numarası.
- `layout`: `dwindle` veya `master-stack`.
- `launch`: ilk satır uygulamanın yolu/adı, sonraki her satır bir argüman.
- `settings`, `quit`, `reload`, `close`, floating/fullscreen: argüman yok.

## Duvar kâğıdı seçenekleri

Varsayılan içerik, özel kayıt bulunmayan monitörlerde kullanılır. Monitör
arka planı kayıtları içeriği değiştirir; ses, manuel duraklatma, pil/fullscreen
politikaları ve slayt süresi bütün monitörler için ortaktır. Birden fazla videoda
ses açılırsa her videonun sesi çalabilir; varsayılan sessiz ve ses seviyesi sıfırdır.

| İçerik | Davranış |
| --- | --- |
| `color` | Yalnızca seçili düz renk |
| `image` | WIC'in açabildiği yerel resim; GIF'in ilk karesi |
| `slideshow` | Her satırda bir resim yolu; sırayla ve döngüde |
| `video` | Windows Media Foundation codec desteğiyle yerel video, döngüde |

Dosyalar tam yol olabilir. Göreli yollar ayar dosyasının klasörüne göre çözülür.
Video için MP4/H.264 gibi sistemin desteklediği bir dosya kullanılabilir;
her format/codec kombinasyonunun çalışacağı garanti edilmez. Windows N/KN'de
medya bileşenleri ayrıca gerekli olabilir. İnternet akışı ve harici oynatıcı yoktur.

`fill` alanı doldurup kırpar, `fit` oranı koruyarak sığdırır, `stretch` uzatır,
`center` ortalar. Kalan alan zemin rengiyle doldurulur. Resimlerde 64 megapiksel
sınırı vardır. Slayt süresi 5–86400 saniye arasındadır. Video politikaları saniyelik
kontrolle yenilenir; manuel ses/duraklatma uygulanınca kaynak baştan açılmaz.

Wallpaper açıldığında Hyprsill'in masaüstü katmanı Explorer simgelerini örtebilir.
Sağ tık ayarları açar. Wallpaper'ı kapatmak veya Hyprsill'den çıkmak kendi katmanını
kaldırır; Windows arka plan tercihi korunur. Çözülemeyen dosyada düz renk kalır;
sonraki slayt bozuksa son başarılı resim korunur ve hata bildirilir.

## İzin sonrasında kontrol edilecekler

- Boş/hatalı sayılar, renkler, çakışan kısayollar ve çıkış kısayolunu silme.
- Kaydet, iptal, çoklu uygula; harici editör çakışması, salt okunur dosya, yedek.
- Bütün kayıt listeleri, uzun sayfalarda kaydırma ve klavye ile gezinme.
- Monitör ekle/çıkar, negatif koordinatlar, karma DPI ve masaüstü katmanı sırası.
- Resim yerleşimleri, bozuk dosya, slayt listesi, büyük resim sınırı.
- Video döngüsü, ses/sessiz, manuel/pil/fullscreen duraklama, eksik codec/medya altyapısı.
- Normal çıkış ve hata çıkışında wallpaper/video pencerelerinin kaldırılması.

Bu liste çalıştırılmadı. Derleme başarısı görsel veya davranışsal onay değildir.
