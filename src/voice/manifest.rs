use crate::voice::components::Component;

pub const WHISPER_WINDOWS: Component = Component {
    name: "whisper-server-windows",
    version: "b5907",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip",
    size: 9_168_428,
    sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
    licence: "MIT",
    destination: "voice/downloads/whisper-server-windows",
};

pub const WHISPER_LINUX: Component = Component {
    name: "whisper-server-linux",
    version: "b5907",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-ubuntu-x64.tar.gz",
    size: 10_413_708,
    sha256: "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd",
    licence: "MIT",
    destination: "voice/downloads/whisper-server-linux",
};

pub const MODEL_SMALL: Component = Component {
    name: "whisper-model-small",
    version: "5359861c739e955e79d9a303bcbc70fb988958b1",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
    size: 190_085_487,
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    licence: "MIT",
    destination: "voice/downloads/whisper-model-small",
};

pub const MODEL_MEDIUM: Component = Component {
    name: "whisper-model-medium",
    version: "5359861c739e955e79d9a303bcbc70fb988958b1",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-medium-q5_0.bin",
    size: 539_212_467,
    sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
    licence: "MIT",
    destination: "voice/downloads/whisper-model-medium",
};

pub const MODEL_TURBO: Component = Component {
    name: "whisper-model-turbo",
    version: "5359861c739e955e79d9a303bcbc70fb988958b1",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
    size: 574_041_195,
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    licence: "MIT",
    destination: "voice/downloads/whisper-model-turbo",
};

pub const PYTHON_WINDOWS: Component = Component {
    name: "python-windows",
    version: "3.11.18+20261215",
    url: "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.11.18%2B20261215-x86_64-pc-windows-msvc-install_only_stripped.tar.gz",
    size: 25_522_169,
    sha256: "6d08094757f2f7a0dc7bd6f64bdbd4cab2210c4ba203344cd496b1d506c0379e",
    licence: "PSF-2.0 and the licences of the bundled libraries",
    destination: "voice/downloads/python-windows",
};

pub const PIPER_WINDOWS: Component = Component {
    name: "piper-tts-windows",
    version: "1.9.2",
    url: "https://files.pythonhosted.org/packages/2e/22/61932d4cc8cd39fe970a7ede457e32babee43bbc2b0ace51e235456ddb57/piper_tts-1.9.2-cp39-abi3-win_amd64.whl",
    size: 34_802_488,
    sha256: "0c89e953a9a8dd43fbac1137774607a6d8dc41364575c8ac743e17f5b1ff526c",
    licence: "GPL-3.0-or-later",
    destination: "voice/downloads/piper-tts-windows",
};

pub const ORT_WINDOWS: Component = Component {
    name: "onnxruntime-windows",
    version: "1.32.0",
    url: "https://files.pythonhosted.org/packages/07/ff/c797464da311c580ec477077a5c65d7841599a46c35392b5978c0a5ae9a4/onnxruntime-1.32.0-cp311-cp311-win_amd64.whl",
    size: 16_695_880,
    sha256: "d7e0c45cc5f456ad7805e6dd256a7662736cda9c2fd17becae194eb3c2f6df72",
    licence: "MIT",
    destination: "voice/downloads/onnxruntime-windows",
};

pub const NUMPY_WINDOWS: Component = Component {
    name: "numpy-windows",
    version: "2.4.6",
    url: "https://files.pythonhosted.org/packages/c5/31/7fc6239c12bce7e931463251cca4426c465e1876ba3cc785402ef4dd8f4e/numpy-2.4.6-cp311-cp311-win_amd64.whl",
    size: 12_608_406,
    sha256: "1e254a00cdf42b1e4d5b3d68d33af63268d41340d8885df2ab6470f2e1500147",
    licence: "BSD-3-Clause and others",
    destination: "voice/downloads/numpy-windows",
};

pub const PROTOBUF_WINDOWS: Component = Component {
    name: "protobuf-windows",
    version: "7.37.1",
    url: "https://files.pythonhosted.org/packages/42/58/ad17a11e101083565f338e9d21aa31bff4a10a81cbfec25f3dc6153bee11/protobuf-7.37.1-cp310-abi3-win_amd64.whl",
    size: 473_735,
    sha256: "95e9203bdda228df098d4edee78602d00d31939189cddebd488e2c3990834cc8",
    licence: "BSD-3-Clause",
    destination: "voice/downloads/protobuf-windows",
};

pub const PYTHON_LINUX: Component = Component {
    name: "python-linux",
    version: "3.11.18+20261215",
    url: "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.11.18%2B20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz",
    size: 28_534_998,
    sha256: "5f30d27b1b62ad31d6a229d8da25a8d331fecde5ee64f8aef0ed53be0dadd0a3",
    licence: "PSF-2.0 and the licences of the bundled libraries",
    destination: "voice/downloads/python-linux",
};

pub const PIPER_LINUX: Component = Component {
    name: "piper-tts-linux",
    version: "1.9.2",
    url: "https://files.pythonhosted.org/packages/3d/45/fc821cfc3d380a754f7056aebbaf89d3b836130466842d29870e347c8dd3/piper_tts-1.9.2-cp39-abi3-manylinux_2_17_x86_64.manylinux2014_x86_64.manylinux_2_28_x86_64.whl",
    size: 34_809_967,
    sha256: "d6a62533362dc536efba5a71723a53c12676466904bea0ffe0d9e731b2e212a5",
    licence: "GPL-3.0-or-later",
    destination: "voice/downloads/piper-tts-linux",
};

pub const ORT_LINUX: Component = Component {
    name: "onnxruntime-linux",
    version: "1.32.0",
    url: "https://files.pythonhosted.org/packages/1d/46/e6f356c9539d2eed44126de3421a81e217da2ad91b22dc11b379cb1e384f/onnxruntime-1.32.0-cp311-cp311-manylinux_2_28_x86_64.whl",
    size: 27_773_237,
    sha256: "5a34fc4dfeb5a7b4a74c95dcba1e773d722abda720b474edf1b0c419dc6d163d",
    licence: "MIT",
    destination: "voice/downloads/onnxruntime-linux",
};

pub const NUMPY_LINUX: Component = Component {
    name: "numpy-linux",
    version: "2.4.6",
    url: "https://files.pythonhosted.org/packages/02/03/74fe2a4cb3817d94d86402f2506554130a2f01414e299b5a843e5a8a957f/numpy-2.4.6-cp311-cp311-manylinux_2_27_x86_64.manylinux_2_28_x86_64.whl",
    size: 16_918_164,
    sha256: "89cd468399cfd2504718f0ba50e410dca55a170b61a02ad92bb18c8a65186e93",
    licence: "BSD-3-Clause and others",
    destination: "voice/downloads/numpy-linux",
};

pub const PROTOBUF_LINUX: Component = Component {
    name: "protobuf-linux",
    version: "7.37.1",
    url: "https://files.pythonhosted.org/packages/75/4d/b7a3fe939b2401acba4492e7b19881c001cc3de7a2e500147cb7832b880c/protobuf-7.37.1-cp310-abi3-manylinux2014_x86_64.whl",
    size: 360_691,
    sha256: "bd78ca54d30a0569dafd4230d20891906145c06a98343e83bf71b186fca81417",
    licence: "BSD-3-Clause",
    destination: "voice/downloads/protobuf-linux",
};

pub const PYTHON_MAC: Component = Component {
    name: "python-mac",
    version: "3.11.18+20261215",
    url: "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.11.18%2B20261215-aarch64-apple-darwin-install_only_stripped.tar.gz",
    size: 24_527_281,
    sha256: "4532afc17efb9c01267f8ff8e691b5cbd7479e5dfa77c8987043c8d6124af2c8",
    licence: "PSF-2.0 and the licences of the bundled libraries",
    destination: "voice/downloads/python-mac",
};

pub const PIPER_MAC: Component = Component {
    name: "piper-tts-mac",
    version: "1.9.2",
    url: "https://files.pythonhosted.org/packages/f7/ba/7fb6260d4ec651c83ed95790ee8e1315d71db6293abde0ddadea00be6448/piper_tts-1.9.2-cp39-abi3-macosx_11_0_arm64.whl",
    size: 34_798_340,
    sha256: "447eb299213b9629ca89f453934ae73f7044693332ac7e3a353a4207974d5b55",
    licence: "GPL-3.0-or-later",
    destination: "voice/downloads/piper-tts-mac",
};

pub const ORT_MAC: Component = Component {
    name: "onnxruntime-mac",
    version: "1.32.0",
    url: "https://files.pythonhosted.org/packages/b7/5d/50be370b540a6cb9ea173503f5418e8315dfe5757400ad7720542d348b94/onnxruntime-1.32.0-cp311-cp311-macosx_14_0_arm64.whl",
    size: 22_506_162,
    sha256: "366b9e53d07812cc5c92822cecf7563b76a8a0f32ba3bb8dd232a206ac3bcb6c",
    licence: "MIT",
    destination: "voice/downloads/onnxruntime-mac",
};

pub const NUMPY_MAC: Component = Component {
    name: "numpy-mac",
    version: "2.4.6",
    url: "https://files.pythonhosted.org/packages/ad/40/40a40ee0ddf7ceb782c49af278894b686e586d65d8c1889c8b5da01a3d7d/numpy-2.4.6-cp311-cp311-macosx_14_0_arm64.whl",
    size: 5_469_159,
    sha256: "4cfe66903cc32a9921a6733d96b19bb6abf310397581bbad89c228f5abaf0ee8",
    licence: "BSD-3-Clause and others",
    destination: "voice/downloads/numpy-mac",
};

pub const PROTOBUF_MAC: Component = Component {
    name: "protobuf-mac",
    version: "7.37.1",
    url: "https://files.pythonhosted.org/packages/ec/5e/92e4f253cdc5a3c5ff1ddddef8342294480e75d7fd36cf3b0329ee21fa67/protobuf-7.37.1-cp310-abi3-macosx_10_9_universal2.whl",
    size: 486_514,
    sha256: "e68478a816f168492354ee05fea56fd114ecf3d19014a9e8bd2afb15ecb82713",
    licence: "BSD-3-Clause",
    destination: "voice/downloads/protobuf-mac",
};

pub const FLATBUFFERS: Component = Component {
    name: "flatbuffers",
    version: "26.12.11",
    url: "https://files.pythonhosted.org/packages/e6/7f/bcc7654037a71c703a330be75a85a76b0b548c8d0edbfe092a662d268724/flatbuffers-26.12.11-py3-none-any.whl",
    size: 30_962,
    sha256: "d66fbef33012bcb895eed8254f91ced8c3d5ef4ed6019ae3fe96195edd53e6b3",
    licence: "Apache-2.0",
    destination: "voice/downloads/flatbuffers",
};

pub const PACKAGING: Component = Component {
    name: "packaging",
    version: "26.4",
    url: "https://files.pythonhosted.org/packages/ba/7b/5504f91c9c2733f693d7759e50ede5d27119d4da7e5836c46d3b5ff81d56/packaging-26.4-py3-none-any.whl",
    size: 140_049,
    sha256: "81383611a09c1bc0b08b76e0fd5829d7c6824c65b27a6aee339da133f4233ea2",
    licence: "Apache-2.0 OR BSD-2-Clause",
    destination: "voice/downloads/packaging",
};

pub const PATHVALIDATE: Component = Component {
    name: "pathvalidate",
    version: "3.3.1",
    url: "https://files.pythonhosted.org/packages/9a/70/875f4a23bfc4731703a5835487d0d2fb999031bd415e7d17c0ae615c18b7/pathvalidate-3.3.1-py3-none-any.whl",
    size: 24_305,
    sha256: "5263baab691f8e1af96092fa5137ee17df5bdfbd6cff1fcac4d6ef4bc2e1735f",
    licence: "MIT",
    destination: "voice/downloads/pathvalidate",
};

pub const DMITRI_ONNX: Component = Component {
    name: "voice-dmitri-onnx",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/ru/ru_RU/dmitri/medium/ru_RU-dmitri-medium.onnx",
    size: 63_221_984,
    sha256: "9ed9941bac7373f2ec1be36627e0e71a349a59ca5522d4363fd50701db05193a",
    licence: "CC0 dataset, CC BY 4.0 base model (hifi_tts_92, voice of Cori Samuel)",
    destination: "voice/downloads/voice-dmitri-onnx",
};

pub const DMITRI_JSON: Component = Component {
    name: "voice-dmitri-json",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/ru/ru_RU/dmitri/medium/ru_RU-dmitri-medium.onnx.json",
    size: 6_197,
    sha256: "c3741c9c1558fc38e902fd80d39155c32a7d019d7d17e3a43eac66b7bd3fbe09",
    licence: "CC0 dataset, CC BY 4.0 base model (hifi_tts_92, voice of Cori Samuel)",
    destination: "voice/downloads/voice-dmitri-json",
};

pub const DMITRI_CARD: Component = Component {
    name: "voice-dmitri-card",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/ru/ru_RU/dmitri/medium/MODEL_CARD",
    size: 454,
    sha256: "4da875aca6642bd96f0327705e874cbbcc44bc1790ee1d08b3fc0eb266523e5d",
    licence: "CC0 dataset, CC BY 4.0 base model (hifi_tts_92, voice of Cori Samuel)",
    destination: "voice/downloads/voice-dmitri-card",
};

pub const JOE_ONNX: Component = Component {
    name: "voice-joe-onnx",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/en/en_US/joe/medium/en_US-joe-medium.onnx",
    size: 63_221_984,
    sha256: "abf4b998e34045cbd00eaf050de2de620f81ded6eb8b85a24b022a1c2b3f08d2",
    licence: "CC0",
    destination: "voice/downloads/voice-joe-onnx",
};

pub const JOE_JSON: Component = Component {
    name: "voice-joe-json",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/en/en_US/joe/medium/en_US-joe-medium.onnx.json",
    size: 6_284,
    sha256: "9b91a652090ffa8a49e36569afa9acc8ead2b3a22a950e8e6ca11914f3e85d56",
    licence: "CC0",
    destination: "voice/downloads/voice-joe-json",
};

pub const JOE_CARD: Component = Component {
    name: "voice-joe-card",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/en/en_US/joe/medium/MODEL_CARD",
    size: 423,
    sha256: "4b319248135916e8f5433ce7a9fe5271026b05cb598bab05807b22cb17fd129b",
    licence: "CC0",
    destination: "voice/downloads/voice-joe-card",
};

pub const ISSAI_ONNX: Component = Component {
    name: "voice-issai-onnx",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/kk/kk_KZ/issai/high/kk_KZ-issai-high.onnx",
    size: 127_864_258,
    sha256: "4dee767c893e8535da821447d12cb030e3569e11254c14030a1da5d8b2222c16",
    licence: "CC BY 4.0, ISSAI Kazakh_TTS dataset (github.com/IS2AI/Kazakh_TTS)",
    destination: "voice/downloads/voice-issai-onnx",
};

pub const ISSAI_JSON: Component = Component {
    name: "voice-issai-json",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/kk/kk_KZ/issai/high/kk_KZ-issai-high.onnx.json",
    size: 4_358,
    sha256: "eb145ac8712b87beda9f0266e95b98cad76acce89d4626cd8b1408234e9842f0",
    licence: "CC BY 4.0, ISSAI Kazakh_TTS dataset (github.com/IS2AI/Kazakh_TTS)",
    destination: "voice/downloads/voice-issai-json",
};

pub const ISSAI_CARD: Component = Component {
    name: "voice-issai-card",
    version: "6992629d6fdfcf57cbf19cae34e747a532a390f6",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/6992629d6fdfcf57cbf19cae34e747a532a390f6/kk/kk_KZ/issai/high/MODEL_CARD",
    size: 237,
    sha256: "1b0704348a17a5f84fba84caa20d14a116eea9953bb9bc147ada4234d18687a2",
    licence: "CC BY 4.0, ISSAI Kazakh_TTS dataset (github.com/IS2AI/Kazakh_TTS)",
    destination: "voice/downloads/voice-issai-card",
};

pub const FFMPEG_WINDOWS: Component = Component {
    name: "ffmpeg-windows",
    version: "9.1",
    url: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip",
    size: 119_467_219,
    sha256: "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd",
    licence: "GPL-3.0",
    destination: "voice/downloads/ffmpeg-windows",
};
