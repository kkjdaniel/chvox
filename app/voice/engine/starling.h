#pragma once

#include "engine/framework/core/backend.h"

#include <memory>
#include <string>
#include <vector>

namespace chvox {

// Starling, Chvox's own voice to voice model. Speech goes in, and the same speech in another voice comes out:
//
//   ContentVec    speech -> features: which sounds are made, 50 times a second, whoever makes them
//   Starling      features and pitch -> a mel spectrogram of the new voice
//   Vocos         the mel spectrogram -> sound
//
// One file has all three. It takes the same length every time, as the graphs are built for it once.
class Starling {
public:
    Starling(const std::string & file, engine::core::BackendConfig backend);
    ~Starling();

    // `sound` is at 16 kHz. `pitch` is that of the new voice in hertz, 0 where there is none, for each frame of 256
    // samples at 24 kHz. Returns the sound from the frame `first` on, at 24 kHz.
    std::vector<float> convert(const std::vector<float> & sound, const std::vector<float> & pitch, size_t first);

    // The usual pitch of the voice, and how much it varies, both in octaves (log2 of hertz).
    float usual_pitch() const;
    float pitch_spread() const;

private:
    struct Parts;
    std::unique_ptr<Parts> parts_;
};

}  // namespace chvox
