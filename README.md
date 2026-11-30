# SimplePDF

Windows에서 PDF를 읽고, 문구를 직접 수정하고, Word·Excel·이미지로 변환하는 데스크톱 앱입니다. 문서는 PC에서 처리하며, PDF 보기와 편집에 계정이 필요하지 않습니다.

**[Windows x64 설치 파일 다운로드](https://github.com/hois56/SimplePDF/releases/download/v1.1.0/SimplePDF-Setup-1.1.0.exe)** · [포터블 ZIP (이전 버전 1.0.3)](https://github.com/hois56/SimplePDF/releases/download/v1.0.3/SimplePDF-1.0.3-portable.zip)

## 1.1.0 (2026-11-30)

- 탭을 드래그하는 중에 바로 별도 일반 창으로 분리됩니다. 원래 창이 최대화된 상태라면 그대로 유지됩니다.
- 분리한 창을 탭 표시줄로 다시 가져오면 탭으로 합칠 수 있습니다. 분리한 창을 화면 상단으로 끌면 Windows 기본 최대화를 사용할 수 있습니다.
- 두 PDF를 나란히 표시하고, 동시 스크롤을 켜거나 끌 수 있습니다.


## 사용하기

Windows 10 버전 2004 이상 또는 Windows 11에서 설치 파일을 실행하세요. PDF를 더블클릭해서 열려면 Windows 기본 앱 설정에서 `.pdf`에 SimplePDF를 지정하세요. 포터블 버전은 ZIP 전체를 풀고 `SimplePDF.exe`를 실행하세요.

- PDF 여러 개를 한 줄의 탭으로 열고, 책갈피와 문서 검색으로 이동할 수 있습니다. 페이지 맞춤과 두 페이지 보기를 지원합니다.
- 문서 위의 텍스트를 클릭해 그 자리에서 수정하고, 글꼴·크기·색상을 조정할 수 있습니다.
- PDF에 이미지를 추가하거나 기존 사진을 같은 자리에 교체할 수 있습니다. 이미지 편집 중에는 사진 위에 원본 픽셀 크기가 표시되며, 사진을 우클릭하면 PNG로 저장할 수 있습니다.
- PDF 페이지를 병합·추출·회전하거나 순서를 바꿀 수 있습니다.
- PDF를 Word 문서, Excel 표, PNG 또는 JPG로 내보낼 수 있습니다. Office 문서를 PDF로 변환할 때는 해당 Microsoft Office 앱이 필요합니다.
- **변환** 메뉴에서 **Word · PowerPoint · Excel → PDF**를 선택한 뒤 저장 위치를 지정하세요. 설치 후 탐색기에서 문서를 우클릭하고 **PDF로 변환**을 선택하면 원본 옆에 PDF가 생깁니다. Windows 11에서는 탐색기 확장을 설치하면 첫 우클릭 메뉴에 표시됩니다. 파일명이 겹치면 새 PDF에 번호가 붙습니다.

자세한 조작법과 변환 지원 범위는 [사용 설명서](사용방법.txt)에 있습니다.

## 소스에서 빌드

Windows x64에서 Rust와 해당 도구 체인의 C/C++ 링커를 준비한 뒤 PowerShell에서 실행하세요. 렌더링에 사용하는 PDFium DLL과 라이선스는 저장소에 포함돼 있습니다.

```powershell
.\build.ps1
.\target\release\SimplePDF.exe --self-test .\target\self-test
```

설치 파일을 만들려면 Inno Setup 6, MinGW-w64의 g++, Windows SDK의 MakeAppx 및 SignTool이 필요합니다. 탐색기 패키지에 서명할 인증서는 현재 사용자의 개인 인증서 저장소에 있어야 하며, 설치 대상 PC에서 신뢰해야 합니다.

```powershell
.\build.ps1 -Package -MenuCertificate $env:SIMPLEPDF_SIGNING_THUMBPRINT -InnoCompiler "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
```

빌드한 설치 파일은 `installers` 폴더에 생성됩니다.

## 라이선스

SimplePDF는 [AGPL-3.0-or-later](LICENSE)로 배포합니다. PDFium과 구성 요소의 라이선스는 [PDFium 라이선스 폴더](native/pdfium/BUILD_LICENSES)에 있습니다.

### 영역 블러 및 스캔 PDF 텍스트 선택
- 보기: 텍스트가 없는 페이지의 글자를 드래그하면 Windows OCR로 해당 페이지만 인식하고, 선택한 글자를 Ctrl+C로 복사할 수 있습니다. 원본은 수정하지 않습니다.
- 영역 블러 (U): 사각형을 드래그한 뒤 Ctrl+S로 결과를 저장합니다. 적용한 페이지만 이미지로 변환되며, 영구 보안 가림이 아닙니다. Ctrl+Z로 취소할 수 있습니다.
