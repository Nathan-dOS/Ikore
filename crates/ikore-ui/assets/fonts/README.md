# Typefaces

The typefaces the app carries for its appearance profiles (Feature 28, sublayer 4G). They are
compiled into the binary by `src/appearance/font_catalog.rs`; nothing is downloaded or installed
on the machine. A test compares the SHA-256 below with the embedded bytes.

All of them are under the SIL Open Font License 1.1, which allows them to be shipped with a
program as long as the notice goes along. The license and the copyright of each are in the
`OFL.txt` of its folder. Where a name is reserved, the file has to stay exactly as published.

| Typeface | Version | Origin | Reserved name | Size |
|---|---|---|---|---:|
| Space Grotesk | 2.0.0, **changed** | [floriankarsten/space-grotesk 2.0.0](https://github.com/floriankarsten/space-grotesk/releases/tag/2.0.0) | no | 133 KB |
| IBM Plex Mono | 2.5.0 (files 2.005) | [IBM/plex @ibm/plex-mono@2.5.0](https://github.com/IBM/plex/releases/tag/%40ibm%2Fplex-mono%402.5.0) | "Plex" | 856 KB |
| IBM Plex Sans | 1.3.6 (files 3.006) | [IBM/plex @ibm/plex-sans@1.3.6](https://github.com/IBM/plex/releases/tag/%40ibm%2Fplex-sans%401.3.6) | "Plex" | 1025 KB |
| JetBrains Mono NL | 2.304 | [JetBrains/JetBrainsMono v2.304](https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304) | no | 1025 KB |
| Geist and Geist Mono | 1.10.0 (files 1.900) | [vercel/geist-font v1.10.0](https://github.com/vercel/geist-font/releases/tag/v1.10.0) | no | 1359 KB |
| Source Sans 3 | 3.052 | [adobe-fonts/source-sans 3.052R](https://github.com/adobe-fonts/source-sans/releases/tag/3.052R) | "Source" | 1978 KB |
| Iosevka | 34.9.2, **changed** | [be5invis/Iosevka v34.9.2](https://github.com/be5invis/Iosevka/releases/tag/v34.9.2), `PkgTTF-Iosevka-34.9.2.zip` | no | 1495 KB |
| Nunito Sans | 3.101 | [googlefonts/NunitoSans `058bd7a`](https://github.com/googlefonts/NunitoSans/tree/058bd7a2f33d6ad5ef1df985b3db403622016a8c/fonts/ttf) | no | 559 KB |
| Source Code Pro | 2.042, italic 1.062 | [adobe-fonts/source-code-pro 2.042R-u/1.062R-i](https://github.com/adobe-fonts/source-code-pro/releases/tag/2.042R-u%2F1.062R-i%2F1.026R-vf) | "Source" | 771 KB |
| Atkinson Hyperlegible Next | 2.001 | [googlefonts/atkinson-hyperlegible-next `7925f50`](https://github.com/googlefonts/atkinson-hyperlegible-next/tree/7925f50f649b3813257faf2f4c0b381011f434f1/fonts/ttf) | no | 328 KB |
| Cascadia Mono | 2407.24 | [microsoft/cascadia-code v2407.24](https://github.com/microsoft/cascadia-code/releases/tag/v2407.24) | "Cascadia Code" | 1210 KB |

Two of them are changed, by `scripts/prepare_typefaces.py`:

- **Iosevka** is cut from 11.5 MB to 0.3 MB a weight, without the features that join two signs into
  one drawing.
- **Space Grotesk** gets a name for its weight 600. The file already draws it, but does not list
  it, and Windows would answer with 700.

And two things to know of the others:

- **JetBrains Mono NL** is the official cut of JetBrains Mono without those same features.
- **Cascadia Mono** is byte for byte the file Windows Terminal installs. It lists no 500, so
  Windows answers with a neighbour, as it does today.

Space Grotesk has no italic: Windows slants it.

## Files

| File | SHA-256 |
|---|---|
| `space-grotesk/SpaceGrotesk[wght].ttf` | `3cc6e0071a95871c537f4470f4bc9df5ac773a91b4d243b3931b12ce2a89b77b` |
| `ibm-plex-mono/IBMPlexMono-Bold.ttf` | `74e5eedcfa4596497d34e19023cabdabd3a8c852b903007a5654a59591a72ffb` |
| `ibm-plex-mono/IBMPlexMono-Italic.ttf` | `a55368deb953f594ac18336a1029009ed820e2d9abbb57ad601f61e22bec072b` |
| `ibm-plex-mono/IBMPlexMono-Medium.ttf` | `98fbd727aae340b236955879dabed4d991aac9e8e90b3b2a67ce4a59221cc97c` |
| `ibm-plex-mono/IBMPlexMono-Regular.ttf` | `7c6fbddca4b700be918f5f6183d9bd4464fa427fe435f0b480d77fe2bb8c5a43` |
| `ibm-plex-mono/IBMPlexMono-SemiBold.ttf` | `f04d7c488ddf7d1fa99f2574efc3406ea4cbe17bb1af3a1ab960f84d0c96a172` |
| `ibm-plex-sans/IBMPlexSans-Bold.ttf` | `22f59d358e8b9b9fb38ac6ee26a7ea7263ffa1c89a9056c101acff5add91f5d6` |
| `ibm-plex-sans/IBMPlexSans-Italic.ttf` | `fbcfd6c96fb6188d3d65498e6f8e9719c2a3c0c2932e09255b01bd6d7c78ca12` |
| `ibm-plex-sans/IBMPlexSans-Medium.ttf` | `a494d5a69fa094f7071a9ffbc98e86c85337d1a29f3fc1ff7c2e1c46161ddf27` |
| `ibm-plex-sans/IBMPlexSans-Regular.ttf` | `b47ebd72b5ce53b60f909033ff84d6fc12358cc147e2981f8c321ad3f36246b6` |
| `ibm-plex-sans/IBMPlexSans-SemiBold.ttf` | `c51119b25f4a296da2b66edf3201b9aa1735091ed7efc1fca0313346f3851a4d` |
| `jetbrains-mono/JetBrainsMonoNL-Bold.ttf` | `0198e841824025f8876e5c297f0b9b497ee8d6eb9969710a3328e1303f996ec3` |
| `jetbrains-mono/JetBrainsMonoNL-Italic.ttf` | `c7392a134293e1af1d36fbf04940dd844f632afbf97f8325d1591d3af5096cb8` |
| `jetbrains-mono/JetBrainsMonoNL-Medium.ttf` | `44099e1efefba55637e0abbbf8dd3f526e59523345888a257bb01d39df4af74c` |
| `jetbrains-mono/JetBrainsMonoNL-Regular.ttf` | `fb3b2575d7b0657359707993288f12a7360344d39387bb26050e276d61f6bd2a` |
| `jetbrains-mono/JetBrainsMonoNL-SemiBold.ttf` | `2c5dc6725fdbb0dccf65adceb38fdcd95e5fc8a5b74d5c150e38a5faa02a8945` |
| `geist/Geist-Bold.ttf` | `f911b9088a14bbc90214a8c0c69fed11320f6976fb9445a90029b2196879b2f8` |
| `geist/Geist-Italic.ttf` | `b76acada85b0f3b43260bf43011342f2fe4e45cd8d08cd60fd5228167bbc4a71` |
| `geist/Geist-Medium.ttf` | `a611cc6c46d5d4276a0a48eaa74515770ef05370ed532110a3e555e1840fdc05` |
| `geist/Geist-Regular.ttf` | `bcfc822b25d278866568521de92385dc99b40bd2c3e99db954683d54bf600e70` |
| `geist/Geist-SemiBold.ttf` | `a79334bea16e53922ead1025dc56417df7a01870f07727189f85c57a7ecd8fd1` |
| `geist/GeistMono-Bold.ttf` | `0381234671fc047617773f1f26e6543cf39bf87045dccd6a91c7782251305b1b` |
| `geist/GeistMono-Italic.ttf` | `a39ba97a41f5047f31348844a7f0f1239f2c52e3e212d0678d02bd274d40c873` |
| `geist/GeistMono-Medium.ttf` | `dabddae108229b0e8e7602d27039bd86dd44ac051f920d76d71143399562e3b0` |
| `geist/GeistMono-Regular.ttf` | `73abdbd4a4ec5fbe687fe01a6dd4e6113d8586cf70fa8b1649c954241db5a880` |
| `geist/GeistMono-SemiBold.ttf` | `f061eca506048a12d272697e1f0d8e30a249d0b79a5f444ac542c8a69d4ca885` |
| `source-sans/SourceSans3-Bold.ttf` | `9214b9d95e4231c609802815c2646c98174e2102d0d37f88978a7f8e71006e6a` |
| `source-sans/SourceSans3-It.ttf` | `192afd78f0f54a3c69eaf02d43f4d9a821e9d6110e41d3d25d61a7385cd580e4` |
| `source-sans/SourceSans3-Medium.ttf` | `a7af35c1cab5dd0b29d742f86f2edfdf83fa7ec213643e765c5c51a2dc24edbc` |
| `source-sans/SourceSans3-Regular.ttf` | `4644c81b86ec9caaa76b634889968ed3c4f4f52f054855933acc7c2b21e53b0f` |
| `source-sans/SourceSans3-Semibold.ttf` | `a3f4f8dcf343a8f24dc61951de93f3ba1558b15cd250ba24af8a40e957081b7d` |
| `iosevka/Iosevka-Bold.ttf` | `fc9ad4cdfb943353cc6e6d8d97bba74dec4060a7d157f8f9ad01ff9686670a36` |
| `iosevka/Iosevka-Italic.ttf` | `473cf2aa5b82be1521bc0ecce8411161dfce7ce725919876fb7f0000223ff586` |
| `iosevka/Iosevka-Medium.ttf` | `a0b2c796728721858122a5c3fdb62f72f8f0753ada4b0d2382d9596387eebd54` |
| `iosevka/Iosevka-Regular.ttf` | `9e16dfef1de0cca18113939662e815415f265d2cf0b4a10a0f6938a869f04446` |
| `iosevka/Iosevka-SemiBold.ttf` | `8101fbf38fd331c7b4e6930ed8f4f5e99816f205afbc608ded77a28bd65cb8bf` |
| `nunito-sans/NunitoSans-Bold.ttf` | `9e031fc8f55dbc6ba253dae593f434dc52e1c0a838b4b66cd226cc6ca3463ebc` |
| `nunito-sans/NunitoSans-Italic.ttf` | `286224b8f8680a086515df5c963f57d673a984cf1ffe6233254e2756370754c5` |
| `nunito-sans/NunitoSans-Medium.ttf` | `fcd1b63fe155f79ed604db024a02644969f64e39e26c38834ea810d53d978b53` |
| `nunito-sans/NunitoSans-Regular.ttf` | `cfc5795f8333c94332ec2d2634056a9a7637484f89fa0f6f7d1a4efcfdfb0efa` |
| `source-code-pro/SourceCodePro-Bold.ttf` | `b2095e0d657e6d28dc32444a9dacabab0c9241d0bf39d96371756cc9bdbc3a5f` |
| `source-code-pro/SourceCodePro-It.ttf` | `9c9e0f4d016210a3c5bdfba5262637c5b26ddff4ccc382ebbc781de5961d0042` |
| `source-code-pro/SourceCodePro-Medium.ttf` | `f9dbc746f60c83f5cb1503b19f90729d8195cab6bb67f2b861d4eb257ed86536` |
| `source-code-pro/SourceCodePro-Regular.ttf` | `74bd80d3e42a08517cd7e1108ba3d86f2da29ac0f3065be95e0357956ab9db37` |
| `atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Bold.ttf` | `994414047df66bb4998d01c1cb1eeb4a2ddc4622d1aa56bbb8adbeca7645b041` |
| `atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Italic.ttf` | `b7f8f03ceb28ebadb2de2332b2e869a00e8dbfb5c8e00fdbb06385770c8227e7` |
| `atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Medium.ttf` | `dd50b08b3c560846097d23baaaf6a97ffa20dd077115d23c59df68083b9ea05e` |
| `atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Regular.ttf` | `88ed5c31a71584c7772963b02d04bef1eb7e3d2e9c8b9cb204339b1f82cf432c` |
| `atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-SemiBold.ttf` | `8e2fff779f35ac25239656bb0f3b2bd35959a2009e3dd21a12141c3b9030362b` |
| `cascadia-mono/CascadiaMono.ttf` | `08026f617eea315caca59898784e999f6cdb2d0c34d2040deeb042bcdc359fa2` |
| `cascadia-mono/CascadiaMonoItalic.ttf` | `d9d23dfb03c6844448a24cf0337a657ac99965262874d2e6fb5b82ac0ac08c4d` |
