# apps/web

Trang giới thiệu + xin đồng ý triển khai cho quán net. Một file `index.html` tự chứa, không build.

## Xem trước

Mở thẳng `apps\web\index.html` bằng trình duyệt, hoặc chạy `python -m http.server 8080 --directory apps\web` rồi vào `http://localhost:8080`.

## Đưa lên mạng

- **GitHub Pages**: Settings → Pages → Deploy from branch `main`, thư mục `/apps/web`.
- **Cloudflare Pages**: tạo project, để trống build command, output directory `apps/web`.

## Sửa nội dung

- **Tên thương hiệu**: dòng `var BRAND = "NetSeat";` trong `<script>` ở `<head>` của `index.html` (mọi chỗ khác tự cập nhật; nếu JavaScript bị tắt, HTML vẫn có sẵn chữ `NetSeat`).
- **Email liên hệ**: `hello@example.com` trong thẻ `<form action="mailto:...">` và ở footer.
- **Form endpoint**: đặt `var FORM_ENDPOINT = "https://formspree.io/f/XXXXXXXX";` trong `<script>` ở `<head>` để nhận yêu cầu trực tiếp, không cần ứng dụng email. Để trống thì form giữ `mailto:` như cũ. Giữ nguyên tên các trường; cách này không thêm cookie hay analytics.
