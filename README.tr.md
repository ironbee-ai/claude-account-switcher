# cas — Claude hesap değiştirici

English: [README.md](README.md). Anthropic ile bağlantılı ya da onun onayladığı bir araç değildir.

Bir Mac'te birden çok Claude hesabını yan yana tutar, her hesabın 5 saatlik ve 7 günlük limitini izler ve `claude`'u yeri olan hesapla başlatır. Menü çubuğu uygulaması hesapları ve limitleri gösterir.

Girişleri `cas` yönetmez: her hesap, Claude Code'un kendi `claude auth login` akışıyla ayrı bir `CLAUDE_CONFIG_DIR` klasörüne giriş yapar ve `cas` yalnızca hangi klasörle başlatılacağını seçer. Token'ları kopyalamaz, saklamaz, yenilemez. Tek istisna: hesabın limitini sormak için token'ı okuyup yalnız Anthropic'e gönderir; `cas poll off` bunu kapatır.

## Kurulum

Gereken: macOS, [Homebrew](https://brew.sh), Claude Code (`claude` PATH'te).

```bash
brew install ironbee-ai/tap/cas
```

```bash
cas
```

İlk çalıştırmada bir pencere açılır ([görsel](docs/welcome.png)). **Set Up**'a tıklayınca kurulum tamamlanır ve menü çubuğunda simge belirir. Terminalden yapmak isterseniz `cas setup` aynı işi görür. İkisi de dört şey yapar:

- `~/.claude/settings.json` dosyasına status line'ı ekler; limitler buradan okunur. Başka bir status line varsa dokunmaz.
- Aynı dosyaya, bir tur bittiğinde çalışan iki kanca ekler; açık oturumun başka hesaba geçmesi bunlarla olur. Var olan kancalarınıza dokunmaz.
- `~/.zshrc` dosyasına `alias claude='cas run --'` ekler. Yeni terminalde `claude` yazmak yeterlidir.
- Menü çubuğu uygulamasını başlatır ve her oturum açılışında açılacak şekilde kaydeder. `cas menubar off` bunu geri alır, `cas menubar on` yeniden açar.

Güncellemek için `brew update && brew upgrade cas` çalıştırın; menü çubuğu uygulaması birkaç saniye içinde kendini yeni sürümle yeniden başlatır. Homebrew yeni sürümlere kendiliğinden günde yalnızca bir kez baktığı için `brew update` olmadan o gün çıkan sürüm atlanabilir. Kurulu sürümü `cas --version` gösterir.

Homebrew kullanmıyorsanız Rust araç zinciriyle (1.92 ya da yenisi) kaynaktan derleyebilirsiniz; sonrasında yine `cas` çalıştırılır:

```bash
cargo install --git https://github.com/ironbee-ai/claude-account-switcher cas cas-menubar
```

## Hesap eklemek

```bash
cas add
```

Hesaba `account1`, `account2` gibi bir ad verilir (kendi adınızı da yazabilirsiniz: `cas add is`), tarayıcıda giriş sayfası açılır. Menü çubuğundaki **Add account…** aynı şeyi yapar.

Tarayıcı, claude.ai'de o an açık olan hesapla giriş yapar. Yeni hesap var olan bir hesapla aynı girişe bağlanırsa `cas` bunu söyler ve o hesabı kullanmaz, çünkü ikisi tek limiti paylaşır; tarayıcıda claude.ai'den çıkıp Enter'a basmanız yeterlidir, giriş yeniden başlar. O zamana kadar panel hesabı giriş yapılmış gibi değil, `Same as Default` olarak gösterir. E-postayı önceden doldurmak için: `cas add --email kisi@ornek.com`.

Aynı e-postada iki hesap olabilir: kişisel plan ve bir organizasyondaki koltuk. İkisini ayrı ayrı ekleyin ve giriş sayfasında organizasyonu seçin. `cas` bunları organizasyona göre ayırır ve adresin tekrar ettiği yerde organizasyon adını gösterir.

## Günlük kullanım

Normalde tek yapacağınız `claude` yazmaktır.

- **Yeni oturum:** `claude` hesapları doluluklarıyla listeler ve hangisiyle açılacağını sorar. Enter önerilen hesabı alır: tercih edilen hesapta yer varsa onu, hesap %90'a ulaştıysa sıradaki yeri olan hesabı. Numara ya da hesap adı yazarak başkasını seçersiniz. Tek hesap varken, `--account` verildiğinde ve `claude -p` çalıştırmalarında sormaz.
- **Sormasını istemezseniz:** `cas ask off` ile `claude` sormadan önerilen hesapta açılır.
- **Oturum açıkken hesap dolarsa:** Claude yanıtını bitirdiğinde `cas` oturumu kapatır ve aynı konuşmayı sıradaki yeri olan hesapta yeniden açar. Sizin bir şey yazmanız gerekmez; ekran bir an yenilenir. Status line geçişten önce `near limit: continues on account2 after this turn` yazar.
- **Limit hatasıyla biten tur:** Aynı geçiş yapılır ve yarım kalan iş için Claude'a kendiliğinden "Continue from where you left off." gönderilir.
- **İstediğiniz an elle geçiş:** Oturumu kapatmadan, Claude'un mesaj kutusuna `!cas next` yazın; konuşma sıradaki hesapta sürer. Belirli bir hesap için `!cas next --to account2`. Baştaki `!` komutu Claude'a mesaj olarak göndermez, doğrudan çalıştırır.
- **Oturum kapalıyken:** Terminalde `cas next` son konuşmayı sıradaki hesapta açar.

Açık oturumdaki geçiş bir yeniden başlatmadır, şunları bilin:

- Yalnız tur bittiğinde olur; Claude çalışırken ya da arka planda bir işi sürerken oturumu kesmez.
- O an yazmakta olduğunuz, henüz göndermediğiniz mesaj kaybolur.
- Yeni hesap konuşmayı baştan okur; uzun konuşmalarda geçişten sonraki ilk mesaj normalden fazla limit harcar.
- Yalnız `claude` (yani `cas run`) ile açılan oturumlarda çalışır. `--account` ile açılan oturum kendiliğinden geçmez, ama `!cas next` ile taşınabilir.
- `cas auto off` hem başlangıçtaki seçimi hem açık oturumdaki kendiliğinden geçişi kapatır; `!cas next` yine çalışır.

| Komut | İş |
|---|---|
| `cas` | Hesaplar, limit yüzdeleri, sıfırlanma saatleri |
| `cas add [ad]` | Hesap ekler ve girişi başlatır |
| `cas login <ad>` | Var olan hesapta yeniden giriş |
| `cas next [--to ad]` | Sıradaki (ya da adı verilen) hesaba geçer, konuşmayı sürdürür. Oturum içinde `!cas next` olarak yazılır |
| `cas use <ad>` | Tercih edilen hesabı seçer |
| `cas auto on\|off` | Otomatik geçişi açar ya da kapatır |
| `cas ask on\|off` | Açılışta hangi hesabın kullanılacağını sorar ya da sormaz (varsayılan: sorar) |
| `cas poll on\|off` | Kullanılmayan hesapların limitini Anthropic'e sorar ya da sormaz (varsayılan: sorar) |
| `cas run --account <ad> -- …` | Bir kereliğine belirli hesapla başlatır |
| `cas list --check` | Her girişin geçerliliğini Claude Code'a sorar |
| `cas menubar on\|off` | Menü çubuğu uygulamasını başlatır ya da durdurur |
| `cas rename <ad> <yeni-ad>` | Hesaba başka bir ad verir; giriş yerinde kalır |
| `cas remove <ad>` | Hesabı listeden çıkarır; klasör ve giriş yerinde kalır |

`default` hesabı, `~/.claude` içindeki mevcut girişinizdir.

### Menü çubuğu

Başlıkta yeni oturumun açılacağı hesap ve doluluk oranı durur (`Account 1 12%`). Yanındaki simge aynı oranı gösterir ([görsel](docs/icon-states.svg)): yuvarlak bir bardak, kullanım arttıkça dalgalı bir sıvıyla dolar. Çerçevenin üstü açıksa otomatik geçiş kapalıdır; bardağın içinde ünlem varsa hiçbir hesapta yer yoktur. Simgeye tıklayınca bir panel açılır ([görsel](docs/panel.png)): her hesabın hangi e-postayla giriş yaptığı ve 5 saatlik ile 7 günlük limiti için kullanım kadar dolmuş birer bardak, yanında sıfırlanma saatiyle görünür. Onay işareti `claude`'un şu an açılacağı hesabı gösterir; bir hesaba tıklamak onu tercih edilen yapar, giriş yapılmamış hesaba tıklamak girişi başlatır. Satırın sağındaki çarpı, onay sorduktan sonra hesabı `cas`'tan çıkarır; girişi Mac'te kalır. Ayarlar hesapların altındaki satırlardadır. **Commands** satırı terminalde ya da Claude'un içinde yazılacak komutların kısa listesini açar; birine tıklamak onu panoya kopyalar. Panel başka bir yere tıklayınca kapanır.

## Limitleri güncel tutmak

Status line yalnız o an oturum açık olan hesabı bildirir. Aynı hesabı başka biri kendi makinesinde kullanıyorsa buradaki rakam eskir ve `cas` dolu bir hesabı boş sanabilir. Bu yüzden `cas` limiti Anthropic'e sorar; `cas poll off` ile kapatılır:

- **Ne yapar:** Kaydı eskimiş hesaplar için Anthropic'in kullanım uç noktasına (`api.anthropic.com/api/oauth/usage`) sorar ve gelen yüzdeleri kaydeder.
- **Ne zaman:** Menü çubuğu uygulaması 5 dakikada bir; ayrıca `cas` listesi açılırken, `claude` başlarken ve açık oturum başka hesaba geçmeden hemen önce. Başlangıçta en çok 3 saniye bekler, yanıt gelmezse eldeki rakamla devam eder.
- **Token:** Claude Code'un Keychain'e yazdığı erişim token'ını okur ve yalnız `api.anthropic.com` adresine gönderir. Diske yazmaz, günlüğe yazmaz, yenilemez.
- **Girişin süresi:** Bir giriş yaklaşık 8 saat geçerlidir ve onu yalnız Claude Code yenileyebilir. Bu sürede hiç oturum açılmamış bir hesap için menü çubuğu uygulaması Claude Code'u arka planda birkaç saniyeliğine çalıştırır (`claude --print /usage`; Claude'a hiçbir şey gönderilmez) ve girişi ona yeniletir. Menü çubuğu uygulaması kapalıysa o hesapla bir kez oturum açmanız gerekir.
- **İstek sınırı:** Anthropic bir hesabın kullanımının kısa sürede yalnızca birkaç kez sorulmasına izin verir; fazlasında hesabı bir saate kadar yanıtsız bırakır. `cas` bir hesabı en çok 3 dakikada bir sorar ve Anthropic'in söylediği süre kadar bekler; beklerken `cas list` bunu yazar.
- **Masaüstü uygulamasının kullandığı hesap:** Claude masaüstü uygulaması Code oturumlarını varsayılan hesapta (`~/.claude`) çalıştırır ve o girişi kendisi tutar; terminalin kullanacağı kopya Keychain'den silinir. Bu durumda `cas` hesabın limitini okuyamaz ve terminalde o hesapla oturum açılamaz. Panel satırı `Desktop app only` ve **Read Limits…** ile gösterir; tıklamak ya da `cas login default`, aynı hesaba masaüstü uygulamasının dokunmadığı ayrı bir klasörde (`~/.config/cas/watch`) bir kez daha giriş yaptırır. Sonrasında satır, masaüstünde harcananlar dahil hesabın limitini `limits only` işaretiyle gösterir; terminal oturumları diğer hesaplarda açılır.
- **Eskimiş veri:** Güncelliğini yitiren değer %0 olarak değil `–` olarak gösterilir. Girişi silinmiş hesap `Signed out` yazar.
- **Modele özel haftalık limit:** Bazı planlarda tüm modeller için olan haftalık limitin yanında tek bir model için ayrı bir limit vardır. İkisinden dolu olan oysa panel bardakların altına bir satır ekler (`Fable only 60%`), `cas list` bunun için bir sütun gösterir ve hesabın doluluğu ona göre hesaplanır. Claude Code bunu status line'a bildirmez; yalnızca `cas` Anthropic'e sorarken bilinir.
- **Belgesiz uç nokta:** Claude Code'un kendi kullanım ekranı da burayı okuyor, ama Anthropic bunu belgelemiyor; biçimi değişirse yoklama sessizce durur ve `cas` yine status line verisiyle çalışır.

Varsayılan olarak kapalıdır.

## Claude masaüstü uygulaması

Masaüstü uygulaması kendi girişini kullanır ve hesap değiştirmenin tek yolu uygulamadan çıkış yapıp yeniden girmektir; `cas` bunu yönetemez. Araç, terminaldeki Claude Code içindir. Terminalde açılan bir oturum `/desktop` komutuyla masaüstü uygulamasına taşınabilir, ama orada uygulamanın hesabıyla sürer.

## Nasıl çalışır

```
~/.claude/                    default hesap; ortak verinin kaynağı
~/.claude-accounts/<ad>/      diğer hesaplar (CLAUDE_CONFIG_DIR)
~/.config/cas/profiles.toml   hesap listesi, tercih edilen hesap, ayarlar
~/.config/cas/state/<ad>.json hesabın son bildirdiği limit
```

- **Ortak olanlar:** Her hesap klasöründe `projects`, `file-history`, `todos`, `plans`, `skills`, `agents`, `commands`, `plugins`, `settings.json`, `CLAUDE.md`, `keybindings.json` ve `history.jsonl`, `~/.claude` içindekilere sembolik bağdır. Ayarlar tek yerde durur ve konuşma geçmişi hesaplar arasında ortaktır.
- **Ortak olmayanlar:** Giriş bilgisi. Claude Code her klasör için ayrı bir Keychain kaydı ve ayrı bir `.claude.json` tutar.
- **Limit verisi:** Claude Code, status line komutuna `rate_limits` alanını gönderir. `cas statusline` bunu oturumun hesabına kaydeder. Sıfırlanma saati geçmiş pencere %0 sayılır.
- **Açık oturumda geçiş:** `cas run`, Claude'u alt süreç olarak başlatıp bekler. Tur sonunda çalışan kanca (`cas hook`), oturumun hesabı eşiği geçtiyse ya da tur limit hatasıyla bittiyse bir istek bırakır; `cas run` Claude'u kapatır ve `claude --resume <oturum>` ile sıradaki hesapta açar. Limit hatası veren hesaba bir saat boyunca geri dönülmez.
- **Klasör güveni:** Bir klasöre bir hesap altında "güveniyorum" dediyseniz, `cas` bu yanıtı diğer hesabın `.claude.json` dosyasına da yazar; geçişte aynı soru yeniden sorulmaz.
- **Hesap seçimi:** Önce tercih edilen hesap; iki pencereden biri eşiği geçtiyse listede ondan sonra gelen ilk yeri olan hesap. Hiçbirinde yer yoksa tercih edilen hesap.

Eşiği değiştirmek için `~/.config/cas/profiles.toml` dosyasının başına `threshold = 80` yazın.

## Bilinen sınırlar

- **`cas poll off` ile kapatıldığında limit verisi yalnız kullanılan hesap için güncellenir.** Aynı hesap başka bir makinede de kullanılıyorsa buradaki değer eskir; `SEEN` sütunu verinin yaşını gösterir. Değer eskiyse otomatik seçim dolu bir hesabı seçebilir; o durumda `cas next` kullanın.
- **Status line'daki `rate_limits` yalnız Pro, Max ve Ultra aboneliklerinde** ve oturumun ilk yanıtından sonra gelir.
- **Limit hatasındaki geçiş gerçek bir limitle sınanmadı.** Eşikteki geçiş gerçek iki hesapla denendi; limit hatası yolu yalnız sahte bir Claude ile denendi, çünkü gerçek hatayı üretmek bir hesabı doldurmayı gerektirir.
- **Menü çubuğu bildirimleri "Script Editor" adıyla gelir;** uygulama henüz imzalı bir `.app` paketi değil.

## Kullanım koşulları

Anthropic'in tüketici koşulları hesap giriş bilgisinin başkasıyla paylaşılmasını ve hesabın başkasına kullandırılmasını yasaklıyor; abonelik limitleri de bireysel kullanım varsayımıyla tanımlı. Bu araç bir kişinin kendi hesapları arasında geçmesi için uygundur. Aynı hesaplara birden çok kişinin giriş yapması hesap kapatma riski taşır; ekip kullanımı için Team ya da Enterprise planı bu riski taşımaz.

## Geliştirme

```bash
cargo test
```

`crates/core` hesap, bağ, durum ve seçim mantığını; `crates/cli` komut satırını; `crates/menubar` menü çubuğu uygulamasını içerir.
