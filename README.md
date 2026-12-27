# SimplePDF

Windows에서 PDF를 읽고, 문구를 직접 수정하고, Word·Excel·이미지로 변환하는 데스크톱 앱입니다. 문서는 PC에서 처리하며, PDF 보기와 편집에 계정이 필요하지 않습니다.

**[Windows x64 최신 공개 설치 파일](https://github.com/hois56/SimplePDF/releases/latest)** · [포터블 ZIP (이전 버전 1.0.3)](https://github.com/hois56/SimplePDF/releases/download/v1.0.3/SimplePDF-1.0.3-portable.zip)

## 1.1.26 변경 내용

- [수정] 기본 창에서 분리한 창으로, 또는 분리한 창끼리 PDF 탭을 옮길 수 없던 문제를 수정했습니다.
- [개선] 다른 창의 탭 줄로 끌면 마우스를 놓기 전에 기존 탭이 옆으로 밀리며 새 탭이 들어갈 위치를 보여 주도록 개선했습니다.
- [수정] 작은 화면에서 인쇄 미리보기 창이 화면 높이를 벗어나는 문제를 수정했습니다.
- [개선] 자동 업데이트 설치 전과 완료 후에 변경 내용을 확인할 수 있도록 안내창을 개선했습니다.

## 사용하기

Windows 10 버전 2004 이상 또는 Windows 11에서 설치 파일을 실행하세요. PDF를 더블클릭해서 열려면 Windows 기본 앱 설정에서 `.pdf`에 SimplePDF를 지정하세요. 포터블 버전은 ZIP 전체를 풀고 `SimplePDF.exe`를 실행하세요.

- PDF 여러 개를 한 줄의 탭으로 열고, 책갈피와 문서 검색으로 이동할 수 있습니다. 탭을 끌어 창을 분리하거나 다시 합칠 수 있으며, 탭을 우클릭해 다른 PDF와 나란히 볼 수 있습니다. 한 문서의 두 페이지 보기와는 별개입니다.
- 문서 위의 텍스트를 클릭해 그 자리에서 수정하고, 글꼴·크기·색상을 조정할 수 있습니다.
- PDF에 이미지를 추가하거나 기존 사진을 같은 자리에 교체할 수 있습니다. 이미지 편집 중에는 사진 위에 원본 픽셀 크기가 표시되며, 사진을 우클릭하면 PNG로 저장할 수 있습니다.
- PDF 페이지를 병합·추출·회전하거나 순서를 바꿀 수 있습니다.
- PDF를 Word 문서, Excel 표, PNG 또는 JPG로 내보낼 수 있습니다. Office 문서를 PDF로 변환할 때는 해당 Microsoft Office 앱이 필요합니다.
- 한글 문서(`.hwpx`)는 **Ctrl+O**나 끌어 놓기로 엽니다. 페이지 맞춤(**Ctrl+9**)에서는 휠 한 칸마다 한 쪽씩 넘깁니다. 확대하면 쪽 안에서 스크롤하고, 쪽 끝에서 다음 쪽으로 넘어갑니다. 배율 메뉴에서 **연속 스크롤**도 선택할 수 있습니다. 본문이나 표 셀을 누르면 그 자리에서 글을 고칠 수 있습니다. **Enter**로 문단을 나누고 **Ctrl+Enter**로 적용합니다. 편집 도구에서 굵기, 글자 크기, 문단 정렬을 바꾸거나 본문에 표를 삽입할 수 있습니다.
- **Ctrl+S**는 한글 문서에 저장하고 **Ctrl+Shift+S**는 HWPX 사본을 만듭니다. 편집한 문서를 PDF로 내보내려면 **☰ → PDF로 저장**을 선택하세요.
- **변환** 메뉴에서 **한글(HWPX) · Word · PowerPoint · Excel → PDF**를 선택한 뒤 저장 위치를 지정하세요. 탐색기에서 문서를 우클릭하고 **PDF로 변환**을 선택하면 원본 옆에 PDF가 생깁니다. Windows 11에서 첫 우클릭 메뉴에 이 항목이 없으면 **더 많은 옵션 표시**를 선택하세요. 파일명이 겹치면 새 PDF에 번호가 붙습니다.

자세한 조작법과 변환 지원 범위는 [사용 설명서](사용방법.txt)에 있습니다.

## 자동 업데이트

설치본을 열면 백그라운드에서 최신 버전을 확인합니다. 설치 파일을 내려받아 검증하면 화면 중앙에 알림이 표시됩니다. **지금 설치하고 다시 열기**를 누르거나 작업을 마치고 SimplePDF 창을 모두 닫으면 자동으로 설치한 뒤 새 버전을 엽니다. 문서 저장 확인을 거치며 기존 바로가기와 PDF 기본 앱 설정을 유지합니다. **이번 실행 건너뛰기**를 누르면 다음 실행 때 다시 확인합니다.

## 소스에서 빌드

Windows x64에서 Rust와 해당 도구 체인의 C/C++ 컴파일러 및 링커를 준비한 뒤 PowerShell에서 실행하세요. PDF 렌더링용 PDFium DLL은 저장소에 포함돼 있으며 HWPX 변환용 rhwp는 Cargo가 빌드합니다.

```powershell
.\build.ps1
.\target\release\SimplePDF.exe --self-test .\target\self-test
```

설치 파일을 만들려면 Inno Setup 6, MinGW-w64의 g++, Windows SDK의 MakeAppx 및 SignTool이 필요합니다. 탐색기 패키지에 서명할 인증서는 현재 사용자의 개인 인증서 저장소에 있어야 하며, 설치 대상 PC에서 신뢰해야 합니다.

```powershell
.\build.ps1 -Package -MenuCertificate $env:SIMPLEPDF_SIGNING_THUMBPRINT -InnoCompiler "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
```

빌드한 설치 파일은 `installers` 폴더에 생성됩니다.

자동 업데이트로 배포하려면 [GitHub Releases](https://github.com/hois56/SimplePDF/releases)에서 `v<버전>` 태그의 최신 정식 릴리스로 `SimplePDF-Setup-<버전>.exe`를 올립니다. 태그, 파일 이름, 파일에 기록된 버전이 일치해야 합니다. 앱은 GitHub에서 제공하는 SHA-256으로 설치 파일을 검증합니다.

## 라이선스

SimplePDF는 [AGPL-3.0-or-later](LICENSE)로 배포합니다. PDFium과 구성 요소의 라이선스는 [PDFium 라이선스 폴더](native/pdfium/BUILD_LICENSES)에 있습니다.

### 영역 블러 및 스캔 PDF 텍스트 선택
- 보기: 텍스트가 없는 페이지의 글자를 드래그하면 Windows OCR로 해당 페이지만 인식하고, 선택한 글자를 Ctrl+C로 복사할 수 있습니다. 원본은 수정하지 않습니다.
- 영역 블러 (U): 사각형을 드래그한 뒤 Ctrl+S로 결과를 저장합니다. 적용한 페이지만 이미지로 변환되며, 영구 보안 가림이 아닙니다. Ctrl+Z로 취소할 수 있습니다.
