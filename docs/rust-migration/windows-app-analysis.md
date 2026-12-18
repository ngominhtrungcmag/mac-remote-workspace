# Đặc tả hành vi RDP tham chiếu Windows App trên macOS

## Phạm vi

Tài liệu phục vụ quyết định tương thích cho Rust/GPUI với máy Windows kết nối trực tiếp qua RDP. Phạm vi bàn giao là `docs/rust-migration/windows-app-analysis.md`. FR-021 áp dụng cho kiểm chứng RDP nhúng. FR-016, TC-014 và SEC-T06 áp dụng cho đường mở client ngoài, gồm trường hợp thiếu client và yêu cầu giữ bí mật ngoài đối số, URL, hồ sơ sinh tự động và nhật ký. Đợt này chỉ đọc metadata công khai của bundle cục bộ và tài liệu công khai. Swift, triển khai Rust, thu lưu lượng RDP, chạy ứng dụng, dữ liệu người dùng, dịch ngược và kết nối máy chủ nằm ngoài phạm vi.

## Đã xác minh

- Máy kiểm tra báo macOS 27.4 (26D5036g), arm64. `/Applications/Windows App.app` có ID `com.microsoft.rdc.macos`, phiên bản 11.4.5 (3151), macOS tối thiểu 15.0 và executable universal `x86_64 arm64`. Thư mục `Contents/_MASReceipt` hiện diện, nội dung receipt chưa được đọc.
- `codesign --verify --deep --strict` xác minh thành công bundle Windows App. `spctl` chấp nhận bundle với nguồn Mac App Store và chữ ký Apple Mac OS Application Signing, Team ID `UBF8T346G9`.
- SHA-256 của ZIP chính thức `craft-anything-cli-0.7.0-macos-universal.zip` khớp giá trị công bố `e1d3e13ac019096f48650b08870e8b35d2cfc5db829a83b5fbfaefa47a48f2eb`. CLI trong ZIP đạt kiểm tra chữ ký nghiêm ngặt và notarization. `spctl` từ chối binary vì đối tượng kiểm tra là CLI độc lập. Binary từ ZIP chưa được chạy. [Tệp và digest v0.7.0](https://github.com/storytold/craft-anything/releases/expanded_assets/v0.7.0)
- SHA-256 của DMG chính thức v0.7.0 khớp giá trị công bố `4a0dcc3b03639fc0d35533f17b4d8277f7bb1559eba5aa99966f7a651c20759a`. `stapler validate` xác nhận vé notarization. `spctl` chấp nhận DMG và ứng dụng với nguồn Notarized Developer ID, Learning Machines LLC (`DJ6XS33FX8`). Chữ ký ứng dụng đạt `codesign --verify --deep --strict` và CLI đi kèm đạt `codesign --verify --strict`. [Tệp và digest v0.7.0](https://github.com/storytold/craft-anything/releases/expanded_assets/v0.7.0)
- CLI đi kèm ứng dụng được chạy từ DMG gắn chỉ đọc để kiểm tra Windows App. `apple-slices-list` xác nhận `x86_64` và `arm64`. `apple-plist-show` xác nhận phiên bản, build, bundle ID và macOS tối thiểu nêu trên. `apple-dylibs-resolve --architecture arm64` tìm thấy AppKit, Metal, VideoToolbox, CoreAudio, CoreVideo, Security và Network trong đồ thị phụ thuộc tĩnh. Hành vi sử dụng các framework này vẫn cần kiểm thử khi chạy.
- Microsoft công bố Windows App trên macOS có dynamic resolution, smart sizing, Retina và nhiều màn hình. Tài liệu chuyển hướng mô tả clipboard văn bản, ảnh, tệp, tùy chọn chiều sao chép, thư mục, âm thanh và một số thiết bị. Tính năng còn phụ thuộc loại kết nối, quyền cục bộ và chính sách máy chủ. Đây là bằng chứng tài liệu của nhà cung cấp, với hành vi của bản 11.4.5 vẫn cần chạy đối chứng. [Ma trận tính năng](https://learn.microsoft.com/en-us/windows-app/compare-platforms-features) · [Hiển thị](https://learn.microsoft.com/en-us/windows-app/display-settings?tabs=macos) · [Chuyển hướng](https://learn.microsoft.com/en-us/windows-app/device-audio-folder-redirection-teams?tabs=macos)

## Hành vi đích và căn cứ giao thức

Các yêu cầu dưới đây là tiêu chí chấp nhận cho sản phẩm Rust. Bật từng khả năng theo thương lượng, chính sách máy chủ và lựa chọn của người dùng. Chỉ báo trạng thái phải phân biệt tính năng đang hoạt động, bị chính sách chặn và chưa được hỗ trợ.

### Vòng đời phiên và kết nối lại

- Từ hồ sơ đã xác thực địa chỉ và cổng, mở phiên với trạng thái đang kết nối, xác minh máy chủ, xác thực, hoạt động hoặc lỗi. Cho phép hủy khi đang chờ. Chỉ nhận điều khiển từ người dùng sau khi phiên sẵn sàng. Hiện lỗi có thể xử lý cho timeout, máy chủ từ chối, xác thực thất bại hoặc chứng chỉ lỗi. Đóng phiên giải phóng bộ giải mã, kênh, input capture, audio và tác vụ truyền tệp. Phân biệt ngắt kết nối với đăng xuất Windows, vốn kết thúc phiên từ xa.
- Khi rớt mạng hay máy Mac thức dậy, hiện trạng thái kết nối lại, giới hạn số lần thử và cho phép hủy. Dùng cơ chế auto-reconnect nếu phiên đã thương lượng và máy chủ chấp nhận. Nếu máy chủ từ chối nối lại hoặc yêu cầu đăng nhập, báo trạng thái tương ứng. Áp dụng lại kiểm tra danh tính máy chủ, làm mới bề mặt và trạng thái input. Clipboard, thiết bị và tác vụ dở dang chỉ hoạt động trở lại theo quyền và khả năng của phiên mới. [Trình tự kết nối MS-RDPBCGR](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/023f1e69-cfe8-4ee6-9ee0-7e759fb4e4ee) · [Ngắt do lỗi mạng](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/1b7fd348-7ed0-4187-9478-9815a617d407)

### Đồ họa và nhịp khung hình

- Duy trì thứ tự cập nhật bề mặt, tôn trọng ranh giới frame và gửi ACK theo MS-RDPEGFX khi được thương lượng. Giới hạn công việc giải mã và hàng đợi hiển thị. Có thể gộp các lần trình bày đã lỗi thời khi trạng thái bề mặt đã đầy đủ. Giữ mọi cập nhật mà frame sau phụ thuộc vào. Lên lịch trình bày theo nhịp màn hình, cập nhật vùng thay đổi và giữ nguyên phần còn lại. Tạo lại bề mặt khi máy chủ đổi kích thước hoặc đặt lại pipeline.
- Chỉ công bố codec thực sự triển khai. Kiểm thử bitmap cơ bản và các chế độ AVC420/AVC444 của pipeline nếu hỗ trợ. Dùng giải mã phần cứng khi nền tảng và bitstream tương thích, có đường phần mềm hoặc chế độ tương thích khi không khả dụng. Đo p50/p95 khoảng cách giữa các lần trình bày, input-to-present, độ sâu hàng đợi, CPU/GPU và ổn định bộ nhớ trên cùng fixture. [MS-RDPEGFX](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/) · [Cập nhật bề mặt](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/fb919fce-cc97-4d2b-8cf5-a737a00ef1a6) · [Xử lý cuối frame](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/b140c496-b743-4548-84d9-f3c0b151f374)

### Kích thước, Retina và màn hình

- Hỗ trợ khung cửa sổ và toàn màn hình. Với smart sizing, giữ độ phân giải Windows và co giãn hình đúng tỷ lệ. Với dynamic resolution, gom các sự kiện resize liên tiếp rồi gửi yêu cầu cấu hình hiển thị đáp ứng giới hạn máy chủ. Tiếp tục trình bày cấu hình đang dùng cho đến khi máy chủ áp dụng cấu hình mới. Báo khi yêu cầu bị giới hạn hoặc tính năng không khả dụng.
- Tách point của GPUI, pixel vật lý, scale từng màn hình và tọa độ desktop từ xa. Cập nhật phép biến đổi hình ảnh và con trỏ cùng lúc. Kiểm thử màn hình Retina kết hợp màn hình 1×, màn hình dọc và tọa độ âm quanh màn hình chính. Layout gửi toàn bộ màn hình đang dùng, giới hạn theo capability, không chồng lấn. Khi chuyển fullscreen, thêm hoặc rút màn hình, giữ phiên nếu máy chủ cho phép đổi layout. Chế độ dùng tất cả màn hình và chọn một tập màn hình phải được xác minh riêng. [MS-RDPEDISP Monitor Layout](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpedisp/ea2de591-9203-42cd-9908-be7a55237d1c) · [Trình tự Display Control](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpedisp/bdc90b21-4b14-43bc-9c03-b7fecbfc6a1f)

### Bàn phím, IME và chuột

- Có ánh xạ scancode cho phím vật lý, modifier, phím chức năng và phím tắt Windows. Giữ các phím tắt hệ điều hành theo quy tắc focus đã công bố. Với nhập văn bản Unicode, dùng đường đã thương lượng. Khi dùng IME cục bộ, chỉ gửi nội dung đã commit một lần. Khi thao tác bằng IME phía Windows, gửi chuỗi phím phù hợp với layout từ xa. Thả các phím và nút đang giữ khi đổi focus hoặc mất kết nối để tránh kẹt input.
- Ánh xạ trỏ, click trái/phải/giữa, kéo thả và cuộn dọc/ngang vào đúng màn hình từ xa. Vùng viền ngoài nội dung và cửa sổ mất focus không bắt input RDP. Thử bố cục phím US và một layout khác, tiếng Việt có dấu, IME CJK, ký tự ngoài BMP, chuột và trackpad. [MS-RDPBCGR Input Capabilities](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/b3bc76ae-9ee5-454f-b197-ede845ca69cc) · [Input trên Windows App](https://learn.microsoft.com/en-us/windows-app/input-keyboard-mouse-touch-pen?tabs=macos)

### Clipboard và truyền tệp

- Cho phép từng chiều macOS → Windows và Windows → macOS theo quyền hiệu lực. Với văn bản và ảnh, trao đổi định dạng mà hai bên hiểu, bảo toàn Unicode và kiểm tra kích thước dữ liệu. Đổi focus giữa hai phiên hoặc thay clipboard giữa lúc chờ phản hồi phải giữ đúng nguồn và ngăn vòng lặp đồng bộ.
- Khi dán tệp, đọc metadata trước rồi truyền theo dải và giới hạn bộ nhớ. Kiểm tra kích thước, offset và hỗ trợ tệp lớn trước khi truyền. Yêu cầu kiểm thử có tệp qua mốc 2 GiB với hai bên có và thiếu capability tương ứng. Hiện tiến độ theo byte, kết quả từng tệp và thao tác hủy. Hủy dừng yêu cầu mới, bỏ phản hồi muộn, dọn dữ liệu dở dang thuộc quyền client và báo lỗi khi phía nhận không xác nhận hoàn tất. Giữ an toàn tên/đường dẫn đích, xử lý trùng tên với xác nhận trước khi ghi đè. Kiểm thử dung lượng đĩa cạn, tệp nguồn biến mất, mất kết nối và hủy giữa tệp ở cả hai chiều. [MS-RDPECLIP](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeclip/) · [File Contents Request và capability tệp lớn](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeclip/cbc851d3-4e68-45f4-9292-26872a9209f2)

### Thư mục, thiết bị và âm thanh

- Chuyển hướng thư mục đã được người dùng chọn và cấp quyền. Máy Windows thấy các mục được cấp theo chế độ chỉ đọc hoặc đọc/ghi đã chọn. Giới hạn thao tác trong cây được chia sẻ, kể cả symlink và đường dẫn đi lên. Khi thu hồi quyền hoặc kết thúc phiên, ngừng truy cập và đóng handle. Xác minh chuyển tệp qua thư mục chia sẻ độc lập với clipboard.
- Kiểm tra riêng từng lớp thiết bị như máy in, smart card và camera. Hiện quyền cần thiết và trạng thái lỗi nếu OS hay máy chủ chặn. Hỗ trợ USB nếu lớp cụ thể được thương lượng và có chính sách cho phép. Âm thanh từ Windows có lựa chọn phát ở máy Mac, phát ở máy từ xa hoặc tắt theo chế độ hỗ trợ. Mic là tùy chọn riêng và yêu cầu quyền OS. Khi đổi thiết bị âm thanh, rút thiết bị hoặc wake, tái tạo luồng trong phạm vi quyền đã cấp. [MS-RDPEFS](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpefs/) · [MS-RDPEA](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpea/) · [MS-RDPEAI](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeai/) · [Tổng quan kênh thiết bị MS-RDSOD](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdsod/adcb72b1-ede2-4c73-a9f2-dd13adb0c6b8)

### TLS, NLA, CredSSP và danh tính máy chủ

- TLS bảo vệ kênh. Khi máy chủ yêu cầu NLA, client thương lượng CredSSP trên TLS, xác thực qua cơ chế đã thương lượng và kiểm tra ràng buộc khóa công khai trước khi ủy quyền thông tin đăng nhập. Chính sách Rust phải đánh giá danh tính TLS trước trao đổi NLA có thông tin nhạy cảm. Dùng kiểm tra chuỗi tin cậy, tên đích và thời hạn. Nếu chính sách cho phép tin cậy chứng chỉ tự ký, yêu cầu quyết định rõ ràng và xác minh fingerprint theo đích trước xác thực. Chặn chứng chỉ đã ghim bị thay đổi hoặc ràng buộc CredSSP sai. Xử lý thay chứng chỉ bằng thao tác quản lý tin cậy riêng.
- Từ chối hạ cấp âm thầm; thông báo khi máy chủ yêu cầu chế độ bảo mật không được hỗ trợ. Giữ credential ngoài nhật ký, đối số, URL và tệp hồ sơ. Dùng máy chủ lab để xác minh rằng từ chối trust, hostname sai, cert hết hạn hoặc cert đã ghim thay đổi đều dừng luồng trước dữ liệu xác thực. [MS-RDPBCGR CredSSP](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/8e11581d-094f-461a-9fde-ba51af90cf8b) · [MS-CSSP trình tự và binding](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-cssp/385a7489-d46b-464c-b224-f7340e308a5c)

## Giả thuyết cần đối chứng

- Windows App có thể dùng giải mã phần cứng với một số tổ hợp codec, máy chủ và phần cứng. Bundle metadata chỉ xác định kiến trúc executable. Cần đo hoạt động decoder và xác định codec đã thương lượng trên fixture.
- UI tiến độ/hủy tệp có thể do shell phía nhận hiển thị. Cần ghi nhận bên hiển thị, hành vi khi hủy và cách dọn file ở từng chiều. Tài liệu clipboard file chỉ xác nhận cơ chế trao đổi ở tầng giao thức.
- Kết nối lại sau sleep, thời điểm gửi cập nhật độ phân giải, cách xử lý mixed DPI và IME phụ thuộc build client/OS và cấu hình Windows. Cần lưu cấu hình và kết quả quan sát cho từng ca.

## Kịch bản parity chưa chạy

Dùng cùng máy Mac, build client, phiên bản Windows, tài khoản thử nghiệm, chính sách, màn hình, thiết bị, mạng và dữ liệu tổng hợp cho Windows App và bản Rust. Ghi riêng kết quả hành vi, lý do giới hạn và chính sách hiệu lực. Đối với TLS và dữ liệu người dùng, áp dụng tiêu chí an toàn Rust ở trên.

| Ca | Thao tác trên fixture | Điều kiện đạt |
| --- | --- | --- |
| Phiên | Kết nối đúng, hủy giữa chừng, sai đăng nhập, ngắt, đăng xuất, kết nối lại | Trạng thái đúng, tài nguyên được thu hồi, phân biệt trở lại phiên cũ với đăng nhập lại |
| Đồ họa | Cuộn chữ, chuyển video, đổi kích thước, thử từng codec và tắt decode phần cứng nếu fixture hỗ trợ | Không có hình cũ sai vùng, hàng đợi có giới hạn, ghi nhịp khung và trạng thái decode trên cùng tải |
| Hiển thị | So smart sizing với dynamic resolution, kéo qua 1×/2×, fullscreen, layout có tọa độ âm, rút màn hình | Độ phân giải Windows theo chế độ đã chọn, con trỏ trúng đích và bố cục hợp lệ khi cấu hình thay đổi |
| Input | Giữ modifier khi đổi focus, gõ tiếng Việt/CJK, dùng phím chức năng, kéo và cuộn qua hai màn hình | Ký tự xuất hiện một lần, không kẹt phím hoặc nút, thao tác đến đúng màn hình |
| Clipboard | Dán chuỗi Unicode, ảnh có alpha và tệp qua lại, thử chính sách một chiều, nhiều phiên, tệp qua 2 GiB và hủy | Dữ liệu/file hash khớp, chiều bị chặn dừng đúng, tiến độ và hủy có kết quả rõ ràng |
| Thiết bị | Chia sẻ thư mục chỉ đọc và đọc/ghi, thử truy cập ngoài cây, thu quyền mic, đổi đầu ra âm thanh và rút thiết bị | Chỉ tài nguyên đã cấp được truy cập, không ghi ngoài phạm vi, luồng âm thanh phục hồi hoặc báo lỗi |
| Gián đoạn | Cắt mạng ngắn/dài, khóa màn hình, sleep/wake trong lúc giữ phím hoặc truyền tệp | Trạng thái và giới hạn retry rõ ràng, không lặp input, tác vụ dở dang có kết quả và không tự cấp lại quyền |
| Trust | CA hợp lệ, self-signed chấp nhận/từ chối, hostname sai, cert hết hạn hoặc đổi, NLA bắt buộc | Danh tính hợp lệ mới đi tiếp, lỗi binding/trust chặn ủy quyền, launcher ngoài không lộ bí mật kể cả khi thiếu client |

Các phép đo live, tương tác Windows App 11.4.5, máy chủ lab và kiểm thử Rust đều chưa được thực hiện trong đợt này.
