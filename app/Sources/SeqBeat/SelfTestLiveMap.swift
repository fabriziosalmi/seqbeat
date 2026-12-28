import AppKit
import Foundation

/// `SEQBEAT_SELFTEST_MODE=livemap`: Live devices and racks, written as Live stores them
/// (with values from the freetekno set), through LiveDeviceMap; each value against the one
/// worked out by hand. Writes `state.json` with every check and the failures, then quits.
@MainActor
enum SelfTestLiveMap {
    static func run(out: URL, log: [String]) {
        var checks: [String: Any] = [:]
        var failures: [String] = []
        func expect(_ name: String, _ got: Float?, _ want: Float, tol: Float = 0.001) {
            checks[name] = got.map { Double($0) } ?? "missing"
            guard let got, abs(got - want) <= tol else { failures.append("\(name): got \(got.map { "\($0)" } ?? "nil"), want \(want)"); return }
        }
        func expectTrue(_ name: String, _ ok: Bool) {
            checks[name] = ok
            if !ok { failures.append(name) }
        }

        // EQ Three on TRAXX1: low at -70 dB is a kill, mid 0.6157 = -4.212 dB, high 1.1634 = +1.315 dB.
        let eq = LiveDeviceMap.map(el("""
            <FilterEQ3><On><Manual Value="true"/></On><GainLo><Manual Value="0.0003162277571"/></GainLo>
            <GainMid><Manual Value="0.6157391667"/></GainMid><GainHi><Manual Value="1.16342282"/></GainHi>
            <FreqLo><Manual Value="119.568298"/></FreqLo><FreqHi><Manual Value="2499.99976"/></FreqHi>
            <LowOn><Manual Value="true"/></LowOn><MidOn><Manual Value="true"/></MidOn><HighOn><Manual Value="true"/></HighOn>
            <Slope><Manual Value="1"/></Slope></FilterEQ3>
            """))
        expectTrue("eq.effect", eq?.effect == "EQ Three")
        expect("eq.low", eq?.values[0], -70)
        expect("eq.mid", eq?.values[1], -4.212)
        expect("eq.high", eq?.values[2], 1.315)
        expect("eq.lowFreq", eq?.values[3], 119.568, tol: 0.01)
        expect("eq.highFreq", eq?.values[4], 2500, tol: 0.01)
        expect("eq.slope", eq?.values[5], 1)
        // A band switched off at unity gain is killed too (return A's low).
        let eqOff = LiveDeviceMap.map(el("""
            <FilterEQ3><GainLo><Manual Value="1"/></GainLo><LowOn><Manual Value="false"/></LowOn></FilterEQ3>
            """))
        expect("eqOff.low", eqOff?.values[0], -70)

        // Utility on 5-ABL3x: 0.70795 = -3.000 dB, Mono is width 0.
        let u = LiveDeviceMap.map(el("""
            <StereoGain><On><Manual Value="true"/></On><Gain><Manual Value="0.7079457641"/></Gain>
            <Mono><Manual Value="true"/></Mono><StereoWidth><Manual Value="1"/></StereoWidth>
            <Balance><Manual Value="0"/></Balance><BassMono><Manual Value="false"/></BassMono></StereoGain>
            """))
        expect("utility.gain", u?.values[0], -3.0)
        expect("utility.width", u?.values[3], 0)
        expectTrue("utility.noBassMonoNote", u?.notes.isEmpty == true)

        // Limiter on TRAXX1: Lookahead 0 = 1.5 ms, Mode 2 = True Peak, switched off and staying off.
        let lim = LiveDeviceMap.map(el("""
            <Limiter><On><Manual Value="false"/></On><Gain><Manual Value="0"/></Gain><Ceiling><Manual Value="-0.2999997139"/></Ceiling>
            <Lookahead><Manual Value="0"/></Lookahead><Mode><Manual Value="2"/></Mode><Maximize><Manual Value="false"/></Maximize></Limiter>
            """))
        expect("limiter.ceiling", lim?.values[1], -0.3)
        expect("limiter.lookahead", lim?.values[3], 0)
        expect("limiter.mode", lim?.values[4], 1)
        expectTrue("limiter.off", lim?.on == false)
        // Maximize: threshold -6 and output -0.5 are a gain of +6 into a -0.5 dB ceiling.
        let max = LiveDeviceMap.map(el("""
            <Limiter><Maximize><Manual Value="true"/></Maximize><MaximizeThreshold><Manual Value="-6"/></MaximizeThreshold>
            <MaximizeOutput><Manual Value="-0.5"/></MaximizeOutput></Limiter>
            """))
        expect("limiterMax.gain", max?.values[0], 6)
        expect("limiterMax.ceiling", max?.values[1], -0.5)

        // Compressor "Flattenator" on DRUMZ: 0.000501 = -66 dB, clamped to -60; attack 0.01 ms to 0.1.
        let c = LiveDeviceMap.map(el("""
            <Compressor2><Threshold><Manual Value="0.0005011872854"/></Threshold><Ratio><Manual Value="1"/></Ratio>
            <Attack><Manual Value="0.009999999776"/></Attack><Release><Manual Value="58.2418327"/></Release>
            <Gain><Manual Value="12"/></Gain><GainCompensation><Manual Value="true"/></GainCompensation>
            <DryWet><Manual Value="0.1507936567"/></DryWet><Model><Manual Value="1"/></Model><Knee><Manual Value="0"/></Knee></Compressor2>
            """))
        expect("comp.threshold", c?.values[0], -60)
        expect("comp.ratio", c?.values[1], 1)
        expect("comp.attack", c?.values[2], 0.1)
        expect("comp.release", c?.values[3], 58.242, tol: 0.01)
        expect("comp.makeup", c?.values[4], 12)
        expect("comp.mix", c?.values[5], 0.1508)
        expectTrue("comp.notes", c?.notes.contains { $0.contains("automatic makeup") } == true)

        // Saturator on KICK>Z.
        let s = LiveDeviceMap.map(el("""
            <Saturator><PreDrive><Manual Value="16.724411"/></PreDrive><Type><Manual Value="1"/></Type>
            <PostDrive><Manual Value="0"/></PostDrive><DryWet><Manual Value="0.9600000381"/></DryWet><ColorOn><Manual Value="false"/></ColorOn></Saturator>
            """))
        expect("sat.drive", s?.values[0], 16.724)
        expect("sat.curve", s?.values[1], 1)
        expect("sat.mix", s?.values[3], 0.96)

        // Drum Buss on KICK>Z: trim 0.50119 = -6.000 dB, output 0.64105 = -3.862 dB.
        let b = LiveDeviceMap.map(el("""
            <DrumBuss><EnableCompression><Manual Value="true"/></EnableCompression><DriveAmount><Manual Value="0"/></DriveAmount>
            <DriveType><Manual Value="0"/></DriveType><CrunchAmount><Manual Value="0"/></CrunchAmount>
            <DampingFrequency><Manual Value="5515.44434"/></DampingFrequency><TransientShaping><Manual Value="0.06349206716"/></TransientShaping>
            <BoomFrequency><Manual Value="48.9994278"/></BoomFrequency><BoomAmount><Manual Value="0"/></BoomAmount>
            <BoomDecay><Manual Value="0.484375"/></BoomDecay><InputTrim><Manual Value="0.5011872053"/></InputTrim>
            <OutputGain><Manual Value="0.641046524"/></OutputGain><DryWet><Manual Value="1"/></DryWet></DrumBuss>
            """))
        expect("buss.trim", b?.values[0], -6.0)
        expect("buss.comp", b?.values[1], 1)
        expect("buss.damp", b?.values[4], 5515.44, tol: 0.01)
        expect("buss.transients", b?.values[5], 0.0635)
        expect("buss.freq", b?.values[7], 49.0)
        expect("buss.output", b?.values[10], -3.862)

        // Delay on return A: index 2 = 3 sixteenths; tone 898.06 x 2^(1.7303 / 2) = 1635.8 Hz.
        let d = LiveDeviceMap.map(el("""
            <Delay><DelayLine_SyncL><Manual Value="true"/></DelayLine_SyncL><DelayLine_SyncedSixteenthL><Manual Value="2"/></DelayLine_SyncedSixteenthL>
            <DelayLine_PingPong><Manual Value="true"/></DelayLine_PingPong><Feedback><Manual Value="0.7539682388"/></Feedback>
            <Filter_On><Manual Value="true"/></Filter_On><Filter_Frequency><Manual Value="898.058777"/></Filter_Frequency>
            <Filter_Bandwidth><Manual Value="1.73026311"/></Filter_Bandwidth><DryWet><Manual Value="0.9047619104"/></DryWet></Delay>
            """))
        expect("delay.time", d?.values[0], 3)
        expect("delay.feedback", d?.values[1], 0.754)
        expect("delay.pingpong", d?.values[2], 1)
        expect("delay.tone", d?.values[3], 1635.8, tol: 0.1)
        expect("delay.mix", d?.values[4], 0.905)

        // A rack like 128 b's Filter Pumper: Dry/Wet (macro 7) picks the chain; Pump (macro 6)
        // at 127 drives the compressor to the end of its ranges.
        func rack(dryWet: Double) -> XMLElement {
            el("""
            <AudioEffectGroupDevice><On><Manual Value="true"/></On>
            <MacroControls.0><Manual Value="31"/></MacroControls.0><MacroControls.6><Manual Value="127"/></MacroControls.6>
            <MacroControls.7><Manual Value="\(dryWet)"/></MacroControls.7>
            <ChainSelector><KeyMidi><Channel Value="16"/><NoteOrController Value="7"/></KeyMidi><Manual Value="0"/>
              <MidiControllerRange><Min Value="0"/><Max Value="127"/></MidiControllerRange></ChainSelector>
            <Branches>
              <AudioEffectBranch><Name><EffectiveName Value="Wet"/></Name>
                <DeviceChain><AudioToAudioDeviceChain><Devices>
                  <Compressor2>
                    <Threshold><KeyMidi><Channel Value="16"/><NoteOrController Value="6"/></KeyMidi><Manual Value="1"/>
                      <MidiControllerRange><Min Value="1"/><Max Value="0.007943280041"/></MidiControllerRange></Threshold>
                    <Ratio><KeyMidi><Channel Value="16"/><NoteOrController Value="6"/></KeyMidi><Manual Value="2"/>
                      <MidiControllerRange><Min Value="1"/><Max Value="340282326356119256160033759537265639424"/></MidiControllerRange></Ratio>
                    <Gain><KeyMidi><Channel Value="16"/><NoteOrController Value="6"/></KeyMidi><Manual Value="0"/>
                      <MidiControllerRange><Min Value="0"/><Max Value="-12"/></MidiControllerRange></Gain>
                  </Compressor2>
                  <AutoFilter><Cutoff><KeyMidi><Channel Value="16"/><NoteOrController Value="0"/></KeyMidi><Manual Value="127"/>
                    <MidiControllerRange><Min Value="20"/><Max Value="135"/></MidiControllerRange></Cutoff></AutoFilter>
                </Devices></AudioToAudioDeviceChain></DeviceChain>
                <BranchSelectorRange><Min Value="1"/><Max Value="127"/><CrossfadeMin Value="126"/><CrossfadeMax Value="127"/></BranchSelectorRange>
                <MixerDevice><Speaker><Manual Value="true"/></Speaker><Volume><Manual Value="0.7079458237"/></Volume></MixerDevice>
              </AudioEffectBranch>
              <AudioEffectBranch><Name><EffectiveName Value="Dry"/></Name>
                <DeviceChain><AudioToAudioDeviceChain><Devices/></AudioToAudioDeviceChain></DeviceChain>
                <BranchSelectorRange><Min Value="0"/><Max Value="126"/><CrossfadeMin Value="0"/><CrossfadeMax Value="0"/></BranchSelectorRange>
                <MixerDevice><Speaker><Manual Value="true"/></Speaker><Volume><Manual Value="1"/></Volume></MixerDevice>
              </AudioEffectBranch>
            </Branches></AudioEffectGroupDevice>
            """)
        }
        let wet = LiveDeviceMap.rackChain(rack(dryWet: 127))
        expectTrue("rack127.wet", wet?.name == "Wet" && wet?.devices.count == 2)
        expect("rack127.volumeDb", wet.flatMap { $0.volumeDb.map(Float.init) }, -3.0)
        let dry = LiveDeviceMap.rackChain(rack(dryWet: 0))
        expectTrue("rack0.dry", dry?.name == "Dry" && dry?.devices.isEmpty == true)
        expectTrue("rack39.mixed", LiveDeviceMap.rackChain(rack(dryWet: 39)) == nil)
        // The crossfade law on its own: Wet fades in from 1 to 126, Dry fades out from 0 to 126.
        let branches = rack(dryWet: 0).child("Branches")?.children?.compactMap { $0 as? XMLElement } ?? []
        if branches.count == 2 {
            expect("weight.wetHalfIn", Float(LiveDeviceMap.weight(branches[0], 63.5)), 0.5)
            expect("weight.wetFull", Float(LiveDeviceMap.weight(branches[0], 126)), 1)
            expect("weight.dryHalfOut", Float(LiveDeviceMap.weight(branches[1], 63)), 0.5)
            expect("weight.dryOutside", Float(LiveDeviceMap.weight(branches[1], 127)), 0)
        } else {
            failures.append("weight.branches")
        }
        if let wet {
            let pc = LiveDeviceMap.map(wet.devices[0], macros: wet.macros)
            expect("pump.threshold", pc?.values[0], -42.0, tol: 0.01)
            expect("pump.ratio", pc?.values[1], 20)
            expect("pump.makeup", pc?.values[4], -12)
            expectTrue("pump.ratioNote", pc?.notes.contains { $0.contains("over 20:1") } == true)
            // 20 + 115 x 31 / 127 = 48.07 as a note number: 440 x 2^((48.07 - 69) / 12) = 131.35 Hz.
            let af = LiveDeviceMap.map(wet.devices[1], macros: wet.macros)
            expect("pump.cutoff", af?.values[1], 131.35, tol: 0.05)
            // Outside a rack the stored value counts: the same Cutoff 127 is 12.54 kHz.
            let bare = LiveDeviceMap.map(wet.devices[1])
            expect("bare.cutoff", bare?.values[1], 12_543.9, tol: 1)
        }

        // A one-chain rack like the Filter Driver: Rack Volume (macro 6) sets the chain volume
        // over the whole fader, Filter Drive (macro 3) a Utility gain from +3 to -6 dB.
        func driver(volume: Double) -> XMLElement {
            el("""
            <AudioEffectGroupDevice><MacroControls.3><Manual Value="66"/></MacroControls.3><MacroControls.6><Manual Value="\(volume)"/></MacroControls.6>
            <Branches><AudioEffectBranch><Name><EffectiveName Value="Dry"/></Name>
              <DeviceChain><AudioToAudioDeviceChain><Devices>
                <StereoGain><Gain><KeyMidi><Channel Value="16"/><NoteOrController Value="3"/></KeyMidi><Manual Value="1"/>
                  <MidiControllerRange><Min Value="1.41253757"/><Max Value="0.5011872053"/></MidiControllerRange></Gain></StereoGain>
              </Devices></AudioToAudioDeviceChain></DeviceChain>
              <BranchSelectorRange><Min Value="0"/><Max Value="127"/><CrossfadeMin Value="0"/><CrossfadeMax Value="127"/></BranchSelectorRange>
              <MixerDevice><Volume><KeyMidi><Channel Value="16"/><NoteOrController Value="6"/></KeyMidi><Manual Value="1"/>
                <MidiControllerRange><Min Value="0.0003162277571"/><Max Value="1.99526238"/></MidiControllerRange></Volume></MixerDevice>
            </AudioEffectBranch></Branches></AudioEffectGroupDevice>
            """)
        }
        // 107.95 is 0.85 of the fader: 0 dB (linear in amplitude it would be +4.6 dB).
        let d0 = LiveDeviceMap.rackChain(driver(volume: 107.95))
        expect("driver.volume0dB", d0.flatMap { $0.volumeDb.map(Float.init) }, 0)
        expect("driver.volumeTop", LiveDeviceMap.rackChain(driver(volume: 127)).flatMap { $0.volumeDb.map(Float.init) }, 6.0)
        expectTrue("driver.volumeUnknown", LiveDeviceMap.rackChain(driver(volume: 64)).map { $0.volumeDb == nil } == true)
        if let d0, let g = LiveDeviceMap.map(d0.devices[0], macros: d0.macros) {
            // Evenly in dB: 3 - 9 x 66 / 127 = -1.677 dB (evenly in amplitude: -0.55 dB).
            expect("driver.utilityGain", g.values[0], -1.677)
            expectTrue("driver.assumedNote", g.notes.contains { $0.contains("assumed law") })
        } else {
            failures.append("driver.utility")
        }

        // EQ Eight in M/S mode, as Riemann's second: the mid (A) gets a high shelf of +4.83 dB at
        // 2108 Hz, the side (B) a low cut 12 at 24 Hz; two EQ Eights, mid then side, Output on
        // the side one.
        let ms = LiveDeviceMap.devices(el("""
            <Eq8><On><Manual Value="true"/></On><Mode Value="2"/><GlobalGain><Manual Value="-1"/></GlobalGain><Scale><Manual Value="1"/></Scale>
            <Bands.0><ParameterA><IsOn><Manual Value="true"/></IsOn><Mode><Manual Value="2"/></Mode><Freq><Manual Value="27.2372379"/></Freq>
              <Gain><Manual Value="-12.7685947"/></Gain><Q><Manual Value="0.2476154566"/></Q></ParameterA>
              <ParameterB><IsOn><Manual Value="true"/></IsOn><Mode><Manual Value="1"/></Mode><Freq><Manual Value="23.9668159"/></Freq>
              <Gain><Manual Value="0"/></Gain><Q><Manual Value="0.1747036576"/></Q></ParameterB></Bands.0>
            <Bands.3><ParameterA><IsOn><Manual Value="true"/></IsOn><Mode><Manual Value="5"/></Mode><Freq><Manual Value="2108.41431"/></Freq>
              <Gain><Manual Value="4.8347106"/></Gain><Q><Manual Value="0.7071067095"/></Q></ParameterA>
              <ParameterB><IsOn><Manual Value="false"/></IsOn><Mode><Manual Value="3"/></Mode><Freq><Manual Value="500"/></Freq>
              <Gain><Manual Value="0"/></Gain><Q><Manual Value="0.7071067095"/></Q></ParameterB></Bands.3>
            <AdaptiveQ><Manual Value="true"/></AdaptiveQ></Eq8>
            """)) ?? []
        expectTrue("eq8ms.two", ms.count == 2 && ms.allSatisfy { $0.effect == "EQ Eight" })
        if ms.count == 2 {
            expect("eq8ms.midChannel", ms[0].values[40], 3)
            expect("eq8ms.sideChannel", ms[1].values[40], 4)
            expect("eq8ms.midShelfType", ms[0].values[16], 5)
            expect("eq8ms.midShelfFreq", ms[0].values[17], 2108.41, tol: 0.01)
            expect("eq8ms.midShelfGain", ms[0].values[18], 4.835)
            expect("eq8ms.midLowShelf", ms[0].values[3], -12.769)
            expect("eq8ms.sideCutType", ms[1].values[1], 1)
            expect("eq8ms.sideCutQ", ms[1].values[4], 0.1747)
            expect("eq8ms.sideBand4Off", ms[1].values[15], 0)
            expect("eq8ms.midOutput", ms[0].values[41], 0)
            expect("eq8ms.sideOutput", ms[1].values[41], -1)
            expectTrue("eq8ms.adaptiveNote", ms[0].notes.contains { $0.contains("Adaptive Q") })
        }
        // A side with nothing to play is not added: here only A has a band on.
        let one = LiveDeviceMap.devices(el("""
            <Eq8><Mode Value="1"/><Bands.2><ParameterA><IsOn><Manual Value="true"/></IsOn><Mode><Manual Value="3"/></Mode>
              <Freq><Manual Value="1000"/></Freq><Gain><Manual Value="3"/></Gain><Q><Manual Value="1"/></Q></ParameterA>
              <ParameterB><IsOn><Manual Value="true"/></IsOn><Mode><Manual Value="3"/></Mode><Freq><Manual Value="1000"/></Freq>
              <Gain><Manual Value="0"/></Gain><Q><Manual Value="1"/></Q></ParameterB></Bands.2></Eq8>
            """)) ?? []
        expectTrue("eq8lr.onlyLeft", one.count == 1 && one.first?.values[40] == 1)
        // In a rack, a band frequency a macro sets between its ends moves in octaves:
        // Riemann's low cut, macro 0 at 64 over 17.18 to 28 Hz: 17.18 x (28 / 17.18)^(64/127) = 21.97 Hz.
        let cut = el("""
            <Eq8><Mode Value="0"/><Bands.0><ParameterA><IsOn><Manual Value="true"/></IsOn><Mode><Manual Value="0"/></Mode>
              <Freq><KeyMidi><Channel Value="16"/><NoteOrController Value="0"/></KeyMidi><Manual Value="40"/>
                <MidiControllerRange><Min Value="17.1796417"/><Max Value="28"/></MidiControllerRange></Freq>
              <Gain><Manual Value="0"/></Gain><Q><Manual Value="0.7846094966"/></Q></ParameterA></Bands.0></Eq8>
            """)
        let cutMapped = LiveDeviceMap.devices(cut, macros: [64] + Array(repeating: 0, count: 15)) ?? []
        expect("eq8macro.freq", cutMapped.first?.values[2], 21.975, tol: 0.01)
        expectTrue("eq8macro.note", cutMapped.first?.notes.contains { $0.contains("assumed law") } == true)
        // Utility with Bass Mono at 148.9 Hz, as Riemann's.
        let bm = LiveDeviceMap.map(el("""
            <StereoGain><BassMono><Manual Value="true"/></BassMono><BassMonoFrequency><Manual Value="148.912537"/></BassMonoFrequency></StereoGain>
            """))
        expect("utility.bassMono", bm?.values[6], 1)
        expect("utility.bassFreq", bm?.values[7], 148.91, tol: 0.01)
        // A Compressor at Dry/Wet 0 (Riemann's) passes its input: neutral, not added.
        let dryComp = LiveDeviceMap.map(el("""
            <Compressor2><Threshold><Manual Value="1.0405575"/></Threshold><Ratio><Manual Value="4.69"/></Ratio><DryWet><Manual Value="0"/></DryWet></Compressor2>
            """))
        expectTrue("comp.dryWet0Neutral", dryComp?.neutral == true)
        expectTrue("comp.wetNotNeutral", c?.neutral == false)

        // Multiband Dynamics as Riemann's: low input -3 dB, Amount 5%; stored ratios read as
        // 1 / ratio: above 1, 0, 0.359375 are 1:1, infinity (100:1), 2.78:1; below 0.1875,
        // 0.15625, 0.25 are 5.33, 6.4 and 4.
        let mbd = LiveDeviceMap.map(el("""
            <MultibandDynamics><On><Manual Value="true"/></On><SplitLowMid><Manual Value="119.999985"/></SplitLowMid>
            <SplitMidHigh><Manual Value="2499.99951"/></SplitMidHigh><SoftKnee><Manual Value="true"/></SoftKnee>
            <EnvelopeIsPeak><Manual Value="false"/></EnvelopeIsPeak><OutputGain><Manual Value="0"/></OutputGain>
            <GlobalAmount><Manual Value="0.05000001192"/></GlobalAmount><GlobalTime><Manual Value="1"/></GlobalTime>
            <InputGainLow><Manual Value="-3"/></InputGainLow><ActiveLow><Manual Value="true"/></ActiveLow>
            <AboveRatioLow><Manual Value="1"/></AboveRatioLow><AboveRatioMid><Manual Value="0"/></AboveRatioMid>
            <AboveRatioHigh><Manual Value="0.359375"/></AboveRatioHigh><BelowRatioLow><Manual Value="0.1875"/></BelowRatioLow>
            <BelowRatioMid><Manual Value="0.15625"/></BelowRatioMid><BelowRatioHigh><Manual Value="0.25"/></BelowRatioHigh>
            <BelowThresholdLow><Manual Value="-3.25"/></BelowThresholdLow><AboveThresholdLow><Manual Value="0"/></AboveThresholdLow>
            <AttackMid><Manual Value="86.4681702"/></AttackMid><ReleaseHigh><Manual Value="12.3739996"/></ReleaseHigh>
            <SideChain><OnOff><Manual Value="false"/></OnOff></SideChain></MultibandDynamics>
            """))
        expect("mbd.lowInput", mbd?.values[1], -3)
        expect("mbd.lowAbove", mbd?.values[2], 0)
        expect("mbd.lowAboveRatio", mbd?.values[3], 1)
        expect("mbd.lowBelow", mbd?.values[4], -3.25)
        expect("mbd.lowBelowRatio", mbd?.values[5], 5.333)
        expect("mbd.midAboveRatio", mbd?.values[12], 100)
        expect("mbd.midBelowRatio", mbd?.values[14], 6.4)
        expect("mbd.midAttack", mbd?.values[15], 86.468, tol: 0.01)
        expect("mbd.highAboveRatio", mbd?.values[21], 2.7826)
        expect("mbd.highBelowRatio", mbd?.values[23], 4)
        expect("mbd.highRelease", mbd?.values[25], 12.374, tol: 0.01)
        expect("mbd.splitLow", mbd?.values[27], 120, tol: 0.01)
        expect("mbd.splitHigh", mbd?.values[28], 2500, tol: 0.01)
        expect("mbd.amount", mbd?.values[29], 0.05)
        expect("mbd.rms", mbd?.values[31], 0)
        expect("mbd.soft", mbd?.values[32], 1)
        expectTrue("mbd.noSidechainNote", mbd?.notes.contains { $0.contains("sidechain") } == false)

        // Reverb on return B: 1200 ms is Size 0.4535 (10^(-3 x 0.033 / 1.2) = 0.8270, less
        // 0.7, over 0.28); Dry/Wet 55%, predelay 2.5 ms, width 100%.
        let rv = LiveDeviceMap.map(el("""
            <Reverb><On><Manual Value="true"/></On><PreDelay><Manual Value="2.5"/></PreDelay><DecayTime><Manual Value="1200"/></DecayTime>
            <StereoSeparation><Manual Value="100"/></StereoSeparation><MixDirect><Manual Value="0.5500000119"/></MixDirect>
            <FreezeOn><Manual Value="false"/></FreezeOn></Reverb>
            """))
        expect("reverb.size", rv?.values[0], 0.4535)
        expect("reverb.width", rv?.values[2], 1)
        expect("reverb.predelay", rv?.values[3], 2.5)
        expect("reverb.mix", rv?.values[4], 0.55)
        // Decays SeqBeat's Reverb cannot reach play at its ends, Size 1 and 0, and say so.
        for (ms, size) in [(20_000.0, Float(1)), (300.0, Float(0))] {
            let r = LiveDeviceMap.map(el("<Reverb><DecayTime><Manual Value=\"\(ms)\"/></DecayTime></Reverb>"))
            expect("reverb.size_\(Int(ms))ms", r?.values[0], size)
            expectTrue("reverb.endNote_\(Int(ms))ms", r?.notes.contains { $0.contains("nearest end") } == true)
        }
        // Overdrive on 5-ABL3x: Drive 76.19 is 27.43 dB, Tone 71.43 is 500 x 40^0.7143 = 6971 Hz,
        // Dry/Wet 55.47 is 55%.
        let od = LiveDeviceMap.map(el("""
            <Overdrive><MidFreq><Manual Value="321.00058"/></MidFreq><Drive><Manual Value="76.1904755"/></Drive>
            <DryWet><Manual Value="55.46875"/></DryWet><Tone><Manual Value="71.4285736"/></Tone></Overdrive>
            """))
        expectTrue("overdrive.isDrive", od?.effect == "Drive")
        expect("overdrive.drive", od?.values[0], 27.429, tol: 0.01)
        expect("overdrive.tone", od?.values[1], 6971.06, tol: 0.5)
        expect("overdrive.mix", od?.values[2], 0.5547)
        expect("overdrive.output", od?.values[3], 0)

        var json: [String: Any] = ["checks": checks, "failures": failures, "passed": failures.isEmpty, "count": checks.count]
        json["log"] = log
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: out.appendingPathComponent("state.json"))
        }
        NSApp.terminate(nil)
    }

    private static func el(_ xml: String) -> XMLElement {
        (try? XMLElement(xmlString: xml)) ?? XMLElement(name: "invalid")
    }
}
